package app.ssmcp.relay;

public final class DirectoryTest {
    private static void check(boolean value) {
        if (!value) throw new AssertionError();
    }

    private static void pages(int count) {
        int[] expected = {0};
        int start = 0;
        do {
            int end = Directory.appendPage(start, count, i -> check(i == expected[0]++));
            check(end == expected[0]);
            check(end - start == Math.min(24, count - start));
            start = end;
        } while (start < count);
        check(expected[0] == count);
    }

    public static void main(String[] args) {
        for (int count : new int[]{0, 1, 23, 24, 25, 48, 60, 80, 150, 151, 1025}) pages(count);
        for (String mode : new String[]{"0500", "755", "100", "0301"}) check(Directory.executable(mode));
        for (String mode : new String[]{"", "644", "0400", "178", "0755 "}) check(!Directory.executable(mode));
        for (String path : new String[]{"/", "/_users/me", "/_hosts/light", "/_host", "/_users/a/~pc"})
            check(Directory.scope(path));
        for (String path : new String[]{"/_hosts", "/_hosts/", "/_hosts/light/project", "/_users/me/notes", "/skills"})
            check(!Directory.scope(path));
        java.util.List<String> raw = new java.util.ArrayList<>();
        for (int i=50; i>0; i--) raw.add("file" + i);
        java.util.Collections.addAll(raw, "$$skills", "skills", "_skills", "AGENTS.md");
        java.util.List<String> sorted = Directory.ordered(raw, name -> name);
        check(sorted.get(0).equals("AGENTS.md") && sorted.get(1).equals("_skills"));
        check(sorted.get(53).equals("$$skills") && sorted.contains("skills"));
        check(raw.get(0).equals("file50") && raw.size() == sorted.size());
        java.util.Collections.reverse(raw);
        check(Directory.ordered(raw, name -> name).equals(sorted));
        check(Directory.basename("/").equals("/"));
        check(Directory.device("/_users/light/~light"));
        check(!Directory.device("/_users/me/~light"));
        check(!Directory.device("/_users/light/~light/project"));
        check(!Directory.device("/_users/light/bash"));
        check(Directory.name("original", "/_hosts/light/alias").equals("original"));
        for (String name : new String[]{"_skills", "$$skills", "skills", "SKILLS.md", "AGENTS.md",
                "_hosts", "_host", "_users", "_teams", "_shared", "me", "~light", "项目 文件"}) {
            for (String parent : new String[]{"", "/_users", "/_users/me", "/_hosts/light",
                    "/_users/light", "/_users/light/~light", "/_hosts/light/project"}) {
                String path = parent + "/" + name;
                check(Directory.name(name, path).equals(name));
                check(Directory.name("", path).equals(name));
                check(Directory.basename(path).equals(name));
            }
        }
        System.out.println("DirectoryTest passed");
    }
}
