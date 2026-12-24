package app.ssmcp.relay;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Locale;
import java.util.function.Predicate;
import java.util.function.Function;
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

    static boolean scope(String path) {
        return path.equals("/") || path.equals("/_users/me") || path.equals("/_host")
                || device(path) || (path.startsWith("/_hosts/") && path.length() > 8
                && path.indexOf('/', 8) < 0);
    }

    private static int rank(String name) {
        if (name.equals("AGENTS.md")) return 0;
        if (name.equals("_skills")) return 1;
        if (name.equals("$$skills")) return 3;
        return 2;
    }

    // Sort a copy before pagination. Keep the full original item for tap and access actions.
    static <T> List<T> ordered(List<T> input, Function<T,String> name) {
        List<T> result = new ArrayList<>(input);
        result.sort(Comparator.comparingInt((T item) -> rank(name.apply(item)))
                .thenComparing(name, String.CASE_INSENSITIVE_ORDER).thenComparing(name));
        return result;
    }

    // Operate on the returned directory only. Never synthesize a new target path.
    static <T> List<T> visible(List<T> input, Function<T,String> name,
                              Predicate<T> folder, String query, boolean scoped) {
        String needle=query.trim().toLowerCase(Locale.ROOT);
        List<T> result=new ArrayList<>();
        for(T item:input) {
            if(name.apply(item).toLowerCase(Locale.ROOT).contains(needle)) result.add(item);
        }
        result.sort(Comparator.comparingInt((T item)->scoped?rank(name.apply(item)):2)
                .thenComparingInt(item->folder.test(item)?0:1)
                .thenComparing(name,String.CASE_INSENSITIVE_ORDER).thenComparing(name));
        return result;
    }

    /** Canonical prefixes of the current path, with no alias expansion. */
    static List<String> breadcrumbs(String path) {
        List<String> result=new ArrayList<>();
        result.add("/");
        for(int i=1;i<path.length();i++) {
            if(path.charAt(i)=='/') result.add(path.substring(0,i));
        }
        if(!path.equals("/"))result.add(path);
        return result;
    }

    static String basename(String path) {
        return path.equals("/") ? path : path.substring(path.lastIndexOf('/') + 1);
    }

    // Presentation only; the exact canonical catalog path remains /_skills.
    // The separately published ordinary /skills directory must keep its label.
    static String skillsTitle(String path, String name) {
        return "/_skills".equals(path) ? "skills" : name;
    }

    static String name(String reported, String path) {
        return reported.isEmpty() ? basename(path) : reported;
    }
}
