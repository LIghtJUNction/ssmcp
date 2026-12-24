package app.ssmcp.relay;

import android.net.Uri;
import org.json.*;
import java.io.*;
import java.net.URI;
import java.nio.ByteBuffer;
import java.nio.charset.*;
import java.security.MessageDigest;
import java.util.Base64;
import javax.net.ssl.HttpsURLConnection;

/** One isolated, root-scoped shell for a user-selected document. Never reuse a terminal's cwd. */
final class MountFiles implements AutoCloseable {
    static final int TEXT_LIMIT = 256 * 1024;
    private static final int CHUNK = 128 * 1024;
    private static final long TRANSFER_LIMIT = 8L * 1024 * 1024 * 1024;
    private final Main host;
    private final Relay relay;
    private final String epoch;
    private Mcp client;
    private String bearer;

    MountFiles(Main host, Relay relay, String epoch) {
        this.host = host;
        this.relay = relay;
        this.epoch = epoch;
    }

    @Override public void close() {
        if (client != null) client.close();
    }

    private void check() throws IOException {
        if (Thread.currentThread().isInterrupted()) throw new InterruptedIOException();
        if (!relay.current(epoch)) throw new Mcp.Unauthorized();
    }

    private IOException invalid() {
        return new IOException(host.lang("文件响应不完整，请重新检查文件","Incomplete file response. Check the file again."));
    }

    static boolean segment(String name) {
        return !name.trim().isEmpty() && !name.equals(".") && !name.equals("..")
                && name.getBytes(StandardCharsets.UTF_8).length <= 255
                && !name.matches("(?s).*[\\\\/\\p{Cntrl}\\u202a-\\u202e\\u2066-\\u2069].*");
    }

    static boolean absolute(String path) {
        if (!path.startsWith("/") || path.length() > 4096) return false;
        for (String part : path.substring(1).split("/",-1)) if (!segment(part)) return false;
        return true;
    }

    private JSONObject request(String verb,String path,JSONObject params) throws Exception {
        check();
        if (!absolute(path)) throw new IOException(host.lang("文件路径无效","Invalid file path"));
        if (client == null) {
            JSONObject grant=relay.grant();
            bearer = grant.getString("access_token");
            client = new Mcp(relay.endpoint,bearer,grant.optString(AccountIdentity.FIELD,""));
        }
        check();
        JSONObject response = client.shell(new JSONObject().put("command",verb+" "+params.put("path",path)));
        if (response.optBoolean("isError")) {
            if (verb.equals("create") || verb.equals("upload"))
                throw new IOException(host.lang("无法新建，请检查同名文件、写入权限和中继支持","Cannot create file. Check for an existing name, permissions and relay support."));
            throw new IOException(host.lang("无法读写，请检查挂载权限与设备状态","Check mount permissions and device availability."));
        }
        JSONObject result = response.optJSONObject("structuredContent");
        if (result == null || !path.equals(result.optString("path"))) throw invalid();
        return result;
    }

    /** Ranged reads use byte offsets. An interrupted preview is never accepted as editable content. */
    void read(String path, OutputStream output, long max) throws Exception {
        read(path,output,max,host.lang("文件超过编辑上限 256 KiB，请使用下载",
                "Over the 256 KiB editor limit. Download the file instead."));
    }

    void read(String path, OutputStream output, long max, String limitMessage) throws Exception {
        long offset = 0, size = -1;
        do {
            JSONObject r = request("read",path,new JSONObject().put("encoding","base64")
                    .put("offset",offset).put("limit",CHUNK));
            long length = r.getLong("size");
            if (length < 0 || (size >= 0 && size != length) || r.getLong("offset") != offset) throw invalid();
            if (length > max) throw new IOException(limitMessage);
            size = length;
            byte[] bytes = Base64.getDecoder().decode(r.getString("base64"));
            long next = offset + bytes.length;
            if (bytes.length > CHUNK || next > size || next != r.getLong("next_offset")
                    || r.getBoolean("eof") != (next == size) || (next < size && bytes.length == 0)) throw invalid();
            check();
            output.write(bytes);
            offset = next;
        } while (offset < size);
    }

    String load(String path) throws Exception {
        ByteArrayOutputStream content = new ByteArrayOutputStream();
        read(path,content,TEXT_LIMIT);
        try {
            String text = StandardCharsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(content.toByteArray())).toString();
            if (text.indexOf(0) == -1) return text;
        } catch (CharacterCodingException binary) { /* keep non-UTF-8 files intact */ }
        throw new IOException(host.lang("仅支持编辑 UTF-8 文本，可直接下载原文件","Only UTF-8 text can be edited. Download the original instead."));
    }

    void save(String path,String original,String edited) throws Exception {
        byte[] bytes = edited.getBytes(StandardCharsets.UTF_8);
        if (bytes.length > TEXT_LIMIT || edited.indexOf(0) >= 0 || !edited.equals(new String(bytes,StandardCharsets.UTF_8)))
            throw new IOException(host.lang("仅支持 256 KiB 以内的 UTF-8 文本","Use UTF-8 text up to 256 KiB."));
        if (original != null && !original.equals(load(path)))
            throw new IOException(host.lang("远端文件有变化，未覆盖。请先复制你的修改，再重新打开。","Remote file changed. Copy your edits and reopen the file."));
        write(path,bytes,original == null);
    }

    private void write(String path,byte[] bytes,boolean create) throws Exception {
        JSONObject args = new JSONObject().put("base64", Base64.getEncoder().encodeToString(bytes));
        if (create) args.put("mode","0600");
        JSONObject result = request(create?"create":"write",path,args);
        if (!(create?"created":"written").equals(result.optString("status"))) throw invalid();
    }

    private InputStream open(Uri uri) throws IOException {
        InputStream in = host.getContentResolver().openInputStream(uri);
        if (in == null) throw new IOException(host.lang("无法打开所选文件","Cannot open the selected document."));
        return in;
    }

    private static String hex(byte[] bytes) {
        StringBuilder s = new StringBuilder();
        for (byte b:bytes) s.append(Integer.toHexString((b & 255) + 256).substring(1));
        return s.toString();
    }

    /** One create for small files. Large files use SSMCP's create-only, verified upload endpoint. */
    void upload(String path,Uri uri) throws Exception {
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        long length = 0;
        byte[] block = new byte[64 * 1024];
        ByteArrayOutputStream small = new ByteArrayOutputStream();
        try (InputStream src = open(uri)) {
            for (int n; (n = src.read(block)) != -1;) {
                check();
                length += n;
                if (length > TRANSFER_LIMIT) throw new IOException(host.lang("文件超过 8 GiB","File exceeds 8 GiB."));
                digest.update(block,0,n);
                if (length <= TEXT_LIMIT) small.write(block,0,n);
            }
        }
        if (length <= TEXT_LIMIT) {
            write(path,small.toByteArray(),true);
            return;
        }
        if (!path.startsWith("/_hosts/"))
            throw new IOException(host.lang("大文件请从设备的挂载目录上传","Upload large files from a device mount under /_hosts."));
        String sha = hex(digest.digest());
        JSONObject t = request("upload",path,new JSONObject().put("size",length).put("sha256",sha).put("overwrite",false));
        if (!"ready".equals(t.optString("status")) || !"PUT".equals(t.optString("method"))
                || t.getLong("offset") != 0 || t.getLong("size") != length || !sha.equals(t.optString("sha256"))) throw invalid();
        String address = t.getString("url");
        if (!relay.origin.startsWith("https://") || !address.startsWith(relay.origin+"/mcp/_transfer/")
                || !address.substring((relay.origin+"/mcp/_transfer/").length()).matches("[a-f0-9]{64}")) throw invalid();
        check();
        HttpsURLConnection conn = (HttpsURLConnection)URI.create(address).toURL().openConnection();
        try {
            conn.setInstanceFollowRedirects(false);
            conn.setUseCaches(false);
            conn.setConnectTimeout(10000);
            conn.setReadTimeout(30000);
            conn.setRequestMethod("PUT");
            conn.setDoOutput(true);
            conn.setFixedLengthStreamingMode(length);
            conn.setRequestProperty("Content-Type","application/octet-stream");
            conn.setRequestProperty("Upload-Offset","0");
            if (t.optBoolean("requires_authorization")) conn.setRequestProperty("Authorization","Bearer "+bearer);
            try (InputStream in = open(uri); OutputStream out = conn.getOutputStream()) {
                for (int n; (n = in.read(block)) != -1;) {
                    check();
                    out.write(block,0,n);
                }
            }
            if (conn.getResponseCode() != 200) throw invalid();
            try (InputStream in = conn.getInputStream()) {
                ByteArrayOutputStream result = new ByteArrayOutputStream();
                for (int n; (n = in.read(block)) != -1;) {
                    if (result.size() + n > 8192) throw invalid();
                    result.write(block,0,n);
                }
                JSONObject receipt = new JSONObject(result.toString("UTF-8"));
                if (!"complete".equals(receipt.optString("status")) || receipt.getLong("offset") != length
                        || receipt.getLong("size") != length || !sha.equals(receipt.optString("sha256"))) throw invalid();
            }
        } catch (IOException e) {
            // Never surface an HTTP exception containing a transfer URL.
            throw new IOException(host.lang("上传未确认，请刷新目录再检查","Upload unconfirmed. Refresh the directory before retrying."));
        } finally {
            conn.disconnect();
        }
    }
}
