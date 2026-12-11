package app.ssmcp.relay;

public final class DirectoryTest {
    private static void check(boolean value) {
        if (!value) throw new AssertionError();
    }
    public static void main(String[] args) {
        String user = "/_users/light", device = user + "/~light";
        check(Directory.show(user, "~light", true));
        for (String name : new String[]{"SKILLS.md", "bash", "transfers"})
            check(!Directory.show(user, name, true));
        check(Directory.show(user, "docs", false));
        check(Directory.show("/_users/@demo", "hello.txt", true));
        check(Directory.show("/_users/me", "AGENTS.md", true));
        check(Directory.show("/_users/user@site", "docs", true));
        check(!Directory.show(device, "$$skills", false));
        check(!Directory.show(device, "SKILLS.md", false));
        check(!Directory.show("/_hosts/light", "SKILLS.md", false));
        check(Directory.show("/_hosts/light", "AGENTS.md", false));
        check(Directory.label(device).equals("light"));
        check(Directory.breadcrumb(device + "/p2mcp").equals("用户  /  light 的设备  /  light  /  p2mcp"));
        check(Directory.label("/_hosts/light/$$skills").equals("本地技能"));
        for (String name : new String[]{"SKILLS.md", "$$skills", "_skills", "~light", "AGENTS.md"}) {
            check(Directory.show(device + "/project", name, false));
            check(Directory.label(device + "/project/" + name).equals(name));
        }
        System.out.println("DirectoryTest passed");
    }
}
