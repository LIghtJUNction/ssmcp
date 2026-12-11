package app.ssmcp.relay;

public final class DirectoryTest {
    private static void check(boolean value) {
        if (!value) throw new AssertionError();
    }
    public static void main(String[] args) {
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
