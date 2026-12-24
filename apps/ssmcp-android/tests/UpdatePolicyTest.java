package app.ssmcp.relay;

import java.io.IOException;
import java.net.URL;
import java.util.Collections;

public final class UpdatePolicyTest {
    private static final String hash = String.join("", Collections.nCopies(64, "f"));
    private static void check(boolean ok) { if (!ok) throw new AssertionError(); }
    private static void reject(String tag, long code, long size, String sum) throws Exception {
        try {
            new UpdatePolicy(tag, "0.1.6", code, size, sum);
            throw new AssertionError("accepted invalid metadata");
        } catch (IOException expected) {}
    }
    public static void main(String[] args) throws Exception {
        UpdatePolicy u = new UpdatePolicy("v0.21.0", "0.1.6", 7, 56789, hash);
        check(u.url.equals(UpdatePolicy.ROOT + "download/v0.21.0/ssmcp-android.apk"));
        UpdatePolicy android = new UpdatePolicy("android-v0.1.9", "0.1.9", 10, 56789, hash);
        check(android.url.equals(UpdatePolicy.ROOT + "download/android-v0.1.9/ssmcp-android.apk"));
        UpdatePolicy migration = new UpdatePolicy("android-v0.2.14", "0.2.14", 26, 7000000, hash);
        check(migration.url.equals(UpdatePolicy.ROOT + "download/android-v0.2.14/ssmcp-android.apk"));
        UpdatePolicy bundled = new UpdatePolicy("v0.30.3", "0.2.14", 26, 7000000, hash);
        byte[] releaseKey = {3, 4};
        check(migration.matches("app.ssmcp.relay", "app.ssmcp.relay", 25, 26, "0.2.14", releaseKey, releaseKey));
        check(bundled.matches("app.ssmcp.relay", "app.ssmcp.relay", 25, 26, "0.2.14", releaseKey, releaseKey));
        check(!migration.matches("app.ssmcp.relay", "app.ssmcp.relay", 25, 26, "0.2.14", releaseKey, new byte[]{9}));
        check(!migration.matches("app.ssmcp.relay", "app.ssmcp.relay", 26, 26, "0.2.14", releaseKey, releaseKey));
        UpdatePolicy nextManager = new UpdatePolicy("android-v0.2.15", "0.2.15", 27, 7000000, hash);
        check(nextManager.url.equals(UpdatePolicy.ROOT + "download/android-v0.2.15/ssmcp-android.apk"));
        UpdatePolicy nextBundle = new UpdatePolicy("v0.30.4", "0.2.15", 27, 7000000, hash);
        for (int installed : new int[]{25, 26}) {
            check(nextManager.matches("app.ssmcp.relay", "app.ssmcp.relay", installed, 27, "0.2.15", releaseKey, releaseKey));
            check(nextBundle.matches("app.ssmcp.relay", "app.ssmcp.relay", installed, 27, "0.2.15", releaseKey, releaseKey));
        }
        check(!nextManager.matches("app.ssmcp.relay", "app.ssmcp.relay", 26, 27, "0.2.15", releaseKey, new byte[]{9}));
        check(!nextManager.matches("app.ssmcp.relay", "app.ssmcp.relay", 27, 27, "0.2.15", releaseKey, releaseKey));
        UpdatePolicy manager28 = new UpdatePolicy("android-v0.2.16", "0.2.16", 28, 7000000, hash);
        UpdatePolicy bundle28 = new UpdatePolicy("v0.30.5", "0.2.16", 28, 7000000, hash);
        check(manager28.url.equals(UpdatePolicy.ROOT + "download/android-v0.2.16/ssmcp-android.apk"));
        for (int installed : new int[]{25, 26, 27}) {
            check(manager28.matches("app.ssmcp.relay", "app.ssmcp.relay", installed, 28, "0.2.16", releaseKey, releaseKey));
            check(bundle28.matches("app.ssmcp.relay", "app.ssmcp.relay", installed, 28, "0.2.16", releaseKey, releaseKey));
        }
        check(!manager28.matches("app.ssmcp.relay", "app.ssmcp.relay", 27, 28, "0.2.16", releaseKey, new byte[]{9}));
        check(!manager28.matches("app.ssmcp.relay", "app.ssmcp.relay", 28, 28, "0.2.16", releaseKey, releaseKey));
        UpdatePolicy manager29 = new UpdatePolicy("android-v0.2.17", "0.2.17", 29, 7000000, hash);
        UpdatePolicy bundle29 = new UpdatePolicy("v0.30.6", "0.2.17", 29, 7000000, hash);
        check(manager29.url.equals(UpdatePolicy.ROOT + "download/android-v0.2.17/ssmcp-android.apk"));
        for (int installed : new int[]{25, 26, 27, 28}) {
            check(manager29.matches("app.ssmcp.relay", "app.ssmcp.relay", installed, 29, "0.2.17", releaseKey, releaseKey));
            check(bundle29.matches("app.ssmcp.relay", "app.ssmcp.relay", installed, 29, "0.2.17", releaseKey, releaseKey));
        }
        UpdatePolicy bundle30 = new UpdatePolicy("v0.30.7", "0.2.18", 30, 7000000, hash);
        check(bundle30.matches("app.ssmcp.relay", "app.ssmcp.relay", 29, 30, "0.2.18", releaseKey, releaseKey));
        check(!bundle30.matches("app.ssmcp.relay", "app.ssmcp.relay", 30, 30, "0.2.18", releaseKey, releaseKey));
        UpdatePolicy bundle31 = new UpdatePolicy("v0.30.8", "0.2.19", 31, 7000000, hash);
        check(bundle31.matches("app.ssmcp.relay", "app.ssmcp.relay", 30, 31, "0.2.19", releaseKey, releaseKey));
        check(!bundle31.matches("app.ssmcp.relay", "app.ssmcp.relay", 31, 31, "0.2.19", releaseKey, releaseKey));
        UpdatePolicy bundle32 = new UpdatePolicy("v0.30.9", "0.2.20", 32, 7000000, hash);
        check(bundle32.matches("app.ssmcp.relay", "app.ssmcp.relay", 31, 32, "0.2.20", releaseKey, releaseKey));
        check(!bundle32.matches("app.ssmcp.relay", "app.ssmcp.relay", 32, 32, "0.2.20", releaseKey, releaseKey));
        UpdatePolicy bundle33 = new UpdatePolicy("v0.30.10", "0.2.21", 33, 7000000, hash);
        check(bundle33.matches("app.ssmcp.relay", "app.ssmcp.relay", 32, 33, "0.2.21", releaseKey, releaseKey));
        check(!bundle33.matches("app.ssmcp.relay", "app.ssmcp.relay", 33, 33, "0.2.21", releaseKey, releaseKey));
        UpdatePolicy bundle34 = new UpdatePolicy("v0.30.11", "0.2.22", 34, 7000000, hash);
        check(bundle34.matches("app.ssmcp.relay", "app.ssmcp.relay", 32, 34, "0.2.22", releaseKey, releaseKey));
        check(!bundle34.matches("app.ssmcp.relay", "app.ssmcp.relay", 34, 34, "0.2.22", releaseKey, releaseKey));
        UpdatePolicy bundle35 = new UpdatePolicy("v0.30.12", "0.2.23", 35, 7000000, hash);
        check(bundle35.matches("app.ssmcp.relay", "app.ssmcp.relay", 34, 35, "0.2.23", releaseKey, releaseKey));
        check(!bundle35.matches("app.ssmcp.relay", "app.ssmcp.relay", 35, 35, "0.2.23", releaseKey, releaseKey));
        UpdatePolicy bundle36 = new UpdatePolicy("v0.30.13", "0.2.24", 36, 7000000, hash);
        check(bundle36.matches("app.ssmcp.relay", "app.ssmcp.relay", 35, 36, "0.2.24", releaseKey, releaseKey));
        check(!bundle36.matches("app.ssmcp.relay", "app.ssmcp.relay", 36, 36, "0.2.24", releaseKey, releaseKey));
        UpdatePolicy bundle37 = new UpdatePolicy("v0.30.14", "0.2.25", 37, 7000000, hash);
        check(bundle37.matches("app.ssmcp.relay", "app.ssmcp.relay", 36, 37, "0.2.25", releaseKey, releaseKey));
        check(!bundle37.matches("app.ssmcp.relay", "app.ssmcp.relay", 37, 37, "0.2.25", releaseKey, releaseKey));
        UpdatePolicy bundle38 = new UpdatePolicy("v0.30.15", "0.2.26", 38, 7000000, hash);
        check(bundle38.matches("app.ssmcp.relay", "app.ssmcp.relay", 37, 38, "0.2.26", releaseKey, releaseKey));
        check(!bundle38.matches("app.ssmcp.relay", "app.ssmcp.relay", 38, 38, "0.2.26", releaseKey, releaseKey));
        UpdatePolicy bundle39 = new UpdatePolicy("v0.30.16", "0.2.27", 39, 7000000, hash);
        check(bundle39.matches("app.ssmcp.relay", "app.ssmcp.relay", 38, 39, "0.2.27", releaseKey, releaseKey));
        check(!bundle39.matches("app.ssmcp.relay", "app.ssmcp.relay", 39, 39, "0.2.27", releaseKey, releaseKey));
        UpdatePolicy bundle40 = new UpdatePolicy("v0.30.17", "0.2.28", 40, 7000000, hash);
        check(bundle40.matches("app.ssmcp.relay", "app.ssmcp.relay", 39, 40, "0.2.28", releaseKey, releaseKey));
        check(!bundle40.matches("app.ssmcp.relay", "app.ssmcp.relay", 40, 40, "0.2.28", releaseKey, releaseKey));
        UpdatePolicy bundle41 = new UpdatePolicy("v0.30.18", "0.2.29", 41, 7000000, hash);
        check(bundle41.matches("app.ssmcp.relay", "app.ssmcp.relay", 39, 41, "0.2.29", releaseKey, releaseKey));
        check(!bundle41.matches("app.ssmcp.relay", "app.ssmcp.relay", 41, 41, "0.2.29", releaseKey, releaseKey));
        check(!manager29.matches("app.ssmcp.relay", "app.ssmcp.relay", 28, 29, "0.2.17", releaseKey, new byte[]{9}));
        check(!manager29.matches("app.ssmcp.relay", "app.ssmcp.relay", 29, 29, "0.2.17", releaseKey, releaseKey));
        reject("android-v0.1.9", 10, 56789, hash);
        check(UpdatePolicy.trusted(new URL(UpdatePolicy.RAW_FEED)));
        check(!UpdatePolicy.trusted(new URL(UpdatePolicy.RAW_FEED+"?other")));
        check(!UpdatePolicy.trusted(new URL(UpdatePolicy.FEED.replace("ref=main", "ref=other"))));
        check(!UpdatePolicy.trusted(new URL(UpdatePolicy.FEED.replace("/ssmcp/", "/other/"))));
        check(!UpdatePolicy.trusted(new URL(UpdatePolicy.FEED+"?other")));
        check(UpdatePolicy.trusted(new URL(UpdatePolicy.CORE_FEED)));
        byte[] key = {1, 2};
        check(u.matches("app", "app", 6, 7, "0.1.6", key, key));
        check(!u.matches("app", "other", 6, 7, "0.1.6", key, key));
        check(!u.matches("app", "app", 7, 7, "0.1.6", key, key));
        check(!u.matches("app", "app", 8, 7, "0.1.6", key, key));
        check(!u.matches("app", "app", 6, 8, "0.1.6", key, key));
        check(!u.matches("app", "app", 6, 7, "0.1.7", key, key));
        check(!u.matches("app", "app", 6, 7, "0.1.6", key, new byte[]{2}));
        check(!u.matches("app", "app", 6, 7, "0.1.6", null, null));
        reject("../other", 7, 1, hash);
        reject("v1.2.3-rc1", 7, 1, hash);
        reject("v1.2.3", 0, 1, hash);
        reject("v1.2.3", 2, 0, hash);
        reject("v1.2.3", 2, UpdatePolicy.MAX_APK + 1, hash);
        reject("v1.2.3", 7, 1, "bad");
        check(UpdatePolicy.trusted(new URL(UpdatePolicy.FEED)));
        check(UpdatePolicy.trusted(new URL("https://release-assets.githubusercontent.com/path")));
        for (String url : new String[]{"http://github.com/", "https://github.com.example/",
                "https://github.com@evil.example/", "https://github.com:444/"})
            check(!UpdatePolicy.trusted(new URL(url)));
        System.out.println("PASS update hosts, release metadata, package, signer and version checks");
    }
}
