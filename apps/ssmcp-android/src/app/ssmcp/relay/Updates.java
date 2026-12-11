package app.ssmcp.relay;

import android.app.PendingIntent;
import android.content.*;
import android.content.pm.*;
import android.os.Build;
import org.json.JSONObject;
import java.io.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicBoolean;
import javax.net.ssl.HttpsURLConnection;

final class Updates {
    private static final AtomicBoolean running = new AtomicBoolean();
    static final String AUTO = "auto", STATUS = "status";
    static SharedPreferences prefs(Context c) {
        return c.getSharedPreferences("app-updates", Context.MODE_PRIVATE);
    }
    static PackageInfo installed(Context c) {
        try {
            return c.getPackageManager().getPackageInfo(c.getPackageName(), PackageManager.GET_SIGNING_CERTIFICATES);
        } catch (PackageManager.NameNotFoundException e) {
            throw new IllegalStateException(e);
        }
    }

    static void fetch(String address, int limit, OutputStream out) throws IOException {
        URL url = new URL(address);
        for (int n = 0; n < 5 && UpdatePolicy.trusted(url); n++) {
            HttpsURLConnection h = (HttpsURLConnection)url.openConnection();
            h.setUseCaches(false);
            h.setInstanceFollowRedirects(false);
            h.setConnectTimeout(12000);
            h.setReadTimeout(20000);
            h.setRequestProperty("Accept-Encoding", "identity");
            if (UpdatePolicy.FEED.equals(url.toExternalForm())) {
                h.setRequestProperty("Accept", "application/vnd.github.raw+json");
                h.setRequestProperty("User-Agent", "SSMCP-Android");
            }
            try {
                int status = h.getResponseCode();
                if (status == 301 || status == 302 || status == 303 || status == 307 || status == 308) {
                    String location = h.getHeaderField("Location");
                    if (location == null) break;
                    url = new URL(url, location);
                    continue;
                }
                if (status == 404 && (address.equals(UpdatePolicy.FEED) || address.equals(UpdatePolicy.RAW_FEED) || address.equals(UpdatePolicy.CORE_FEED))) throw new NoFeed();
                if (status != 200 || h.getContentLengthLong() > limit) break;
                try (InputStream stream = h.getInputStream()) {
                    byte[] data = new byte[16384];
                    for (int count; (count = stream.read(data)) != -1;) {
                        if (Thread.currentThread().isInterrupted()) throw new InterruptedIOException();
                        if (count > limit) throw new IOException("Oversized download");
                        out.write(data, 0, count);
                        limit -= count;
                    }
                }
                return;
            } finally {
                h.disconnect();
            }
        }
        throw new IOException("Update unavailable");
    }

    private static final class NoFeed extends IOException {}
    private static UpdatePolicy latest() throws Exception {
        IOException failure = null;
        for (String address : new String[]{UpdatePolicy.FEED, UpdatePolicy.RAW_FEED, UpdatePolicy.CORE_FEED}) {
            try {
                return readFeed(address);
            } catch (IOException e) {
                if (Thread.currentThread().isInterrupted()) throw e;
                if (!(e instanceof NoFeed)) failure = e;
            }
        }
        throw failure != null ? failure : new NoFeed();
    }

    private static UpdatePolicy readFeed(String address) throws Exception {
        ByteArrayOutputStream data = new ByteArrayOutputStream();
        fetch(address, 8192, data);
        JSONObject j = new JSONObject(new String(data.toByteArray(), StandardCharsets.UTF_8));
        return new UpdatePolicy(j.getString("tag"), j.getString("versionName"), j.getLong("versionCode"),
                j.getLong("size"), j.getString("sha256"));
    }

    static byte[] signer(PackageInfo p) {
        if (p.signingInfo == null) return null;
        Signature[] keys = p.signingInfo.getApkContentsSigners();
        return keys != null && keys.length == 1 ? keys[0].toByteArray() : null;
    }

    static boolean enabled(Context c) {
        return prefs(c).getBoolean(AUTO, false);
    }
    private static boolean cancelled(Context c, boolean auto) {
        return Thread.currentThread().isInterrupted() || (auto && !enabled(c));
    }

    // A manual install rechecks the feed and stops if the version the user chose changed.
    static void check(Context c, long selected, boolean auto) {
        if (!running.compareAndSet(false, true)) return;
        SharedPreferences p = prefs(c);
        File file = null;
        try {
            if (cancelled(c, auto)) return;
            PackageInfo current = installed(c);
            long code = current.getLongVersionCode();
            UpdatePolicy u = latest();
            if (cancelled(c, auto)) return;
            boolean newer = u.code > code;
            p.edit().putLong("checked", System.currentTimeMillis()).putLong("latest", u.code)
                    .putString("name", u.name).putLong("base", code)
                    .putString(STATUS, newer ? Words.get(c,"发现新版本 ","Update available · ") + u.name : Words.get(c,"已是最新版本","Up to date")).apply();
            if (!newer || (!auto && selected != u.code)) return;
            if (!c.getPackageManager().canRequestPackageInstalls()) {
                p.edit().putString(STATUS, Words.get(c,"请允许 SSMCP 安装应用，再点安装更新","Allow app installation, then tap Install again")).apply();
                return;
            }
            int pending = p.getInt("session", -1);
            PackageInstaller installer = c.getPackageManager().getPackageInstaller();
            if (pending >= 0 && installer.getSessionInfo(pending) != null) {
                if (auto || UpdateResult.confirmation != null) {
                    p.edit().putString(STATUS, Words.get(c,"系统正在等待安装确认","Waiting for installation approval")).apply();
                    return;
                }
                // A manual retry after process death replaces our orphaned confirmation.
                installer.abandonSession(pending);
                p.edit().remove("session").apply();
            }
            file = File.createTempFile("update-", ".apk", c.getCacheDir());
            MessageDigest sha = MessageDigest.getInstance("SHA-256");
            try (OutputStream out = new java.security.DigestOutputStream(new FileOutputStream(file), sha)) {
                fetch(u.url, (int)u.size, out);
            }
            StringBuilder sum = new StringBuilder();
            for (byte b : sha.digest()) sum.append(String.format(Locale.ROOT, "%02x", b & 255));
            if (file.length() != u.size || !u.sha256.contentEquals(sum)) throw new SecurityException();
            PackageInfo apk = c.getPackageManager().getPackageArchiveInfo(
                    file.getPath(), PackageManager.GET_SIGNING_CERTIFICATES);
            if (apk == null || !u.matches(c.getPackageName(), apk.packageName, code, apk.getLongVersionCode(),
                    apk.versionName, signer(current), signer(apk))) throw new SecurityException();
            if (!cancelled(c, auto)) install(c, file, auto);
        } catch (NoFeed e) {
            p.edit().putString(STATUS, Words.get(c,"当前正式版尚未发布应用更新清单","No update manifest available")).apply();
        } catch (SecurityException e) {
            p.edit().putString(STATUS, Words.get(c,"安装包校验失败或系统拒绝安装，已保留当前版本","Package rejected. The current version was kept.")).apply();
        } catch (Exception e) {
            if (!cancelled(c, auto)) p.edit().putString(STATUS, Words.get(c,"更新未完成，请检查网络和存储空间后重试","Check network and storage, then try again")).apply();
        } finally {
            if (file != null) file.delete();
            running.set(false);
        }
    }

    private static void install(Context c, File file, boolean auto) throws Exception {
        PackageInstaller installer = c.getPackageManager().getPackageInstaller();
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(
                PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(c.getPackageName());
        params.setSize(file.length());
        if (Build.VERSION.SDK_INT >= 31) params.setRequireUserAction(
                PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED);
        int id = installer.createSession(params);
        boolean submitted = false;
        try (PackageInstaller.Session session = installer.openSession(id)) {
            try (InputStream in = new FileInputStream(file);
                 OutputStream out = session.openWrite("base.apk", 0, file.length())) {
                byte[] part = new byte[16384];
                for (int n; (n = in.read(part)) != -1;) out.write(part, 0, n);
                session.fsync(out);
            }
            if (cancelled(c, auto)) return;
            Intent result = new Intent(c, UpdateResult.class);
            PendingIntent reply = PendingIntent.getBroadcast(c, id, result,
                    PendingIntent.FLAG_UPDATE_CURRENT | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0));
            prefs(c).edit().putString(STATUS, Words.get(c,"已提交系统安装","Submitted to Android for installation")).putInt("session", id).commit();
            session.commit(reply.getIntentSender());
            submitted = true;
        } finally {
            if (!submitted) installer.abandonSession(id);
        }
    }
}
