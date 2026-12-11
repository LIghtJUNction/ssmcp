package app.ssmcp.relay;

/** The relay owns directory names and visibility. Device detection only selects an icon. */
final class Directory {
    private Directory() {}

    private static boolean account(String path) {
        if (!path.startsWith("/_users/")) return false;
        String id = path.substring(8);
        return !id.isEmpty() && !id.equals("me") && !id.contains("/") && !id.contains("@");
    }

    static boolean device(String path) {
        int split = path.lastIndexOf('/');
        return split > 0 && account(path.substring(0, split))
                && path.startsWith("~", split + 1) && path.length() > split + 2;
    }

    static String basename(String path) {
        return path.equals("/") ? path : path.substring(path.lastIndexOf('/') + 1);
    }

    static String name(String reported, String path) {
        return reported.isEmpty() ? basename(path) : reported;
    }
}
