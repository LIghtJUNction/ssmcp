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
        check(Directory.skillsTitle("/_skills", "_skills").equals("skills"));
        check(Directory.skillsTitle("/skills", "skills").equals("skills"));
        check(Directory.skillsTitle("/_hosts/phone/skills", "skills").equals("skills"));
        check(Directory.skillsTitle("/_hosts/phone/_skills", "_skills").equals("_skills"));
        check(Directory.skillsTitle("/_skills/ssmcp", "ssmcp").equals("ssmcp"));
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
        // Search and sort before pagination, keep exact supplied identity for taps.
        class Entry {
            final String name,path;
            final boolean folder;
            Entry(String n,String p,boolean d){name=n;path=p;folder=d;}
        }
        java.util.List<Entry> entries = new java.util.ArrayList<>();
        for(int i=40;i>=1;i--)entries.add(new Entry("Report"+i+".pdf","/mount/Report"+i+".pdf",false));
        Entry folder=new Entry("report archive","/mount/report archive",true);
        Entry chinese=new Entry("毕业 报告.docx","/mount/毕业 报告.docx",false);
        Entry pinned=new Entry("AGENTS.md","/mount/AGENTS.md",false);
        entries.add(folder);entries.add(chinese);entries.add(pinned);
        java.util.List<Entry> found=Directory.visible(entries,e->e.name,e->e.folder,"  REPORT ",false);
        check(found.size()==41 && found.get(0)==folder && found.get(0).path.equals("/mount/report archive"));
        check(found.contains(entries.get(0)) && found.contains(entries.get(39)));
        check(Directory.visible(entries,e->e.name,e->e.folder,"毕业",false).get(0)==chinese);
        check(Directory.visible(entries,e->e.name,e->e.folder,"missing",false).isEmpty());
        check(Directory.visible(entries,e->e.name,e->e.folder,"",true).get(0)==pinned);
        check(Directory.visible(entries,e->e.name,e->e.folder,"",false).get(0)==folder);
        check(entries.size()==43 && entries.get(0).name.equals("Report40.pdf"));
        check(Directory.breadcrumbs("/").equals(java.util.Arrays.asList("/")));
        check(Directory.breadcrumbs("/_users/light/~pc/项目 文件").equals(java.util.Arrays.asList(
                "/","/_users","/_users/light","/_users/light/~pc","/_users/light/~pc/项目 文件")));
        check(Directory.breadcrumbs("/home/light/a").equals(java.util.Arrays.asList("/","/home","/home/light","/home/light/a")));
        System.out.println("DirectoryTest passed");
    }
}
