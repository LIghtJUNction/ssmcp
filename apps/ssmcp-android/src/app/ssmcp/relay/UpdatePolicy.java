package app.ssmcp.relay;

import java.io.IOException;
import java.net.URL;
import java.util.Arrays;
import java.util.Locale;

/** No relay configuration, cookies or authorization headers enter the updater. */
final class UpdatePolicy {
    static final String ROOT = "https://github.com/LIghtJUNction/ssmcp/releases/";
    static final String FEED = "https://api.github.com/repos/LIghtJUNction/ssmcp/contents/apps/ssmcp-android/update.json?ref=main";
    static final String RAW_FEED = "https://raw.githubusercontent.com/LIghtJUNction/ssmcp/main/apps/ssmcp-android/update.json";
    static final String CORE_FEED = ROOT + "latest/download/ssmcp-android-update.json";
    static final int MAX_APK = 16 * 1024 * 1024;
    final String name, sha256, url;
    final long code, size;

    UpdatePolicy(String tag, String name, long code, long size, String sha256) throws IOException {
        if (!(tag.equals("android-v"+name) || tag.matches("v[0-9]{1,5}\\.[0-9]{1,5}\\.[0-9]{1,5}")) ||
                !name.matches("[0-9]{1,5}\\.[0-9]{1,5}\\.[0-9]{1,5}") ||
                code < 1 || code > Integer.MAX_VALUE || size < 1 || size > MAX_APK ||
                !sha256.matches("[0-9a-f]{64}")) throw new IOException("Invalid update feed");
        this.name = name;
        this.code = code;
        this.size = size;
        this.sha256 = sha256;
        url = ROOT + "download/" + tag + "/ssmcp-android.apk";
    }

    static boolean trusted(URL url) {
        String host = url.getHost().toLowerCase(Locale.ROOT);
        String address = url.toExternalForm();
        return FEED.equals(address) || RAW_FEED.equals(address) || ("https".equals(url.getProtocol()) && url.getUserInfo() == null &&
                (url.getPort() == -1 || url.getPort() == 443) &&
                (host.equals("github.com") || host.equals("release-assets.githubusercontent.com") ||
                 host.equals("objects.githubusercontent.com")));
    }

    boolean matches(String expectedId, String id, long installed, long candidate, String version,
                    byte[] currentKey, byte[] candidateKey) {
        return expectedId.equals(id) && code > installed && code == candidate && name.equals(version)
                && currentKey != null && currentKey.length > 0 && Arrays.equals(currentKey, candidateKey);
    }
}
