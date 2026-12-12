package app.ssmcp.relay;

import java.util.function.IntConsumer;
import java.util.regex.Pattern;

/** Local presentation of the entries supplied by the relay. */
final class Directory {
    static final int PAGE_SIZE = 24;
    private static final Pattern EXECUTABLE = Pattern.compile("0?[1357][0-7]{2}");

    private Directory() {}

    static int appendPage(int start, int count, IntConsumer append) {
        int end = start + Math.min(count - start, PAGE_SIZE);
        for (int i = start; i < end; i++) append.accept(i);
        return end;
    }

    static boolean executable(String mode) {
        return EXECUTABLE.matcher(mode).matches();
    }

    private static boolean account(String path) {
        if (!path.startsWith("/_users/")) return false;
        String id = path.substring(8);
        return !id.isEmpty() && !id.equals("me") && !id.contains("/") && !id.contains("@");
    }

    static boolean device(String path) {
        if (!path.startsWith("/_users/")) return false;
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
