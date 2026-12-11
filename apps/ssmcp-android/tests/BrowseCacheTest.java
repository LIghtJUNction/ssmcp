package app.ssmcp.relay;

/** Runs on a plain JDK. Each case supplies its own monotonic clock values. */
public final class BrowseCacheTest {
    private static void check(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    private static void expiry() {
        BrowseCache<String> c = new BrowseCache<>(3, 20);
        long start = 5_000_000_000L;
        check(c.get("a", start) == null && !c.fresh("a", start), "empty cache");
        c.put("a", "first", 1, start, 10, 30);
        check(c.fresh("a", start), "fresh at insertion");
        c.put("b", "second", 1, start + 8, 10, 30);
        check(c.fresh("a", start + 9), "last fresh millisecond");
        check(!c.fresh("a", start + 10), "fresh threshold is exclusive");
        check("first".equals(c.get("a", start + 10)), "stale value remains readable");
        check(c.fresh("b", start + 10), "entries age independently");
        check("first".equals(c.get("a", start + 29)), "last stale millisecond");
        check(c.get("a", start + 30) == null, "reads must not extend expiry");
        check(!c.fresh("a", start + 30), "expired entry cannot be fresh");
        check("second".equals(c.get("b", start + 30)), "other entry still readable");
        c.put("c", "short", 1, start + 31, 50, 5);
        check(!c.fresh("c", start + 36), "max age wins over a longer freshness window");
    }

    private static void backwardsTime() {
        BrowseCache<String> c = new BrowseCache<>(2, 4);
        c.put("a", "value", 1, 200, 20, 40);
        c.put("b", "other", 1, 200, 20, 40);
        check(!c.fresh("a", 199), "negative age cannot be fresh");
        check(c.get("b", 199) == null, "negative age cannot be read");
    }

    private static void leastRecentlyUsed() {
        BrowseCache<String> c = new BrowseCache<>(2, 100);
        c.put("a", "one", 1, 0, 10, 20);
        c.put("b", "two", 1, 1, 10, 20);
        check("one".equals(c.get("a", 2)), "touch oldest");
        c.put("c", "three", 1, 3, 10, 20);
        check(c.get("b", 4) == null, "evict least recently accessed");
        check("one".equals(c.get("a", 4)) && "three".equals(c.get("c", 4)), "keep recent entries");
    }

    private static void weightLimit() {
        BrowseCache<String> c = new BrowseCache<>(6, 10);
        c.put("a", "one", 3, 10, 20, 50);
        c.put("b", "two", 3, 11, 20, 50);
        c.put("c", "three", 4, 12, 20, 50);
        check("one".equals(c.get("a", 13)), "exact weight fits");
        c.put("d", "four", 7, 14, 20, 50);
        check(c.get("b", 15) == null && c.get("c", 15) == null, "evict enough entries by weight");
        check("one".equals(c.get("a", 15)) && "four".equals(c.get("d", 15)), "weighted LRU");
    }

    private static void replacement() {
        BrowseCache<String> c = new BrowseCache<>(3, 10);
        c.put("a", "old", 8, 100, 2, 10);
        c.put("b", "other", 2, 101, 30, 60);
        c.put("a", "new", 3, 105, 10, 30);
        c.put("c", "extra", 5, 106, 30, 60);
        check("other".equals(c.get("b", 111)), "replacement releases old weight");
        check("new".equals(c.get("a", 111)) && c.fresh("a", 111), "replacement restarts age");
        c.put("a", "too large", 11, 112, 10, 30);
        check(c.get("a", 112) == null && !c.fresh("a", 112), "oversized replacement invalidates old value");
        check("other".equals(c.get("b", 112)) && "extra".equals(c.get("c", 112)), "oversized write is isolated");
    }

    private static void relayIsolation() {
        BrowseCache<String> c = new BrowseCache<>(4, 10);
        String a = "relay-a|/_hosts/light/docs";
        String b = "relay-b|/_hosts/light/docs";
        c.put(a, "alpha", 5, 0, 10, 20);
        c.put(b, "beta", 5, 0, 10, 20);
        check("alpha".equals(c.get(a, 1)) && "beta".equals(c.get(b, 1)), "same path on separate relays");
        c.remove(a);
        c.remove(a);
        check(c.get(a, 2) == null && !c.fresh(a, 2), "remove is idempotent");
        c.put(a, "updated", 5, 3, 10, 20);
        check("beta".equals(c.get(b, 3)), "removing one relay releases only its weight");
        c.clear();
        check(c.get(a, 4) == null && c.get(b, 4) == null, "clear all relays");
        c.put(a, "full", 10, 5, 10, 20);
        check("full".equals(c.get(a, 5)), "clear resets total weight");
    }

    public static void main(String[] args) {
        expiry();
        backwardsTime();
        leastRecentlyUsed();
        weightLimit();
        replacement();
        relayIsolation();
        System.out.println("BrowseCache tests passed.");
    }
}
