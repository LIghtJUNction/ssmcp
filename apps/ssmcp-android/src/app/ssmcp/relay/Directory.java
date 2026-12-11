package app.ssmcp.relay;

/** Labels are presentation only. Navigation and permission checks use the wire path. */
final class Directory {
    private Directory() {}

    static boolean account(String path) {
        if (!path.startsWith("/_users/")) return false;
        String id = path.substring(8);
        return !id.isEmpty() && !id.equals("me") && !id.contains("/") && !id.contains("@");
    }

    static boolean device(String path) {
        int split = path.lastIndexOf('/');
        return split > 0 && account(path.substring(0, split))
                && path.startsWith("~", split + 1) && path.length() > split + 2;
    }

    static boolean mountRoot(String path) {
        return path.equals("/") || path.equals("/_host") || device(path)
                || (path.startsWith("/_hosts/") && path.indexOf('/', 8) < 0);
    }

    static boolean show(String parent, String name, boolean hasDevices) {
        if (hasDevices && account(parent)) return name.startsWith("~") && name.length() > 1;
        if (!mountRoot(parent)) return true;
        if (name.equals("SKILLS.md")) return false;
        if (device(parent) && (name.equals("AGENTS.md") || name.equals("_skills") || name.equals("$$skills")))
            return false;
        return true;
    }

    static String label(String path) {
        switch (path) {
            case "/": return "挂载目录";
            case "/_users": return "用户";
            case "/_users/me": return "我的设置";
            case "/_hosts": return "设备";
            case "/_host": return "当前设备";
            case "/_teams": return "团队";
            case "/_shared": return "共享";
        }
        int split = path.lastIndexOf('/');
        String name = path.substring(split + 1);
        if (device(path)) return name.substring(1);
        String parent = split <= 0 ? "/" : path.substring(0, split);
        if (mountRoot(parent) || parent.equals("/_users/me")) {
            if (name.equals("$$skills")) return "本地技能";
            if (name.equals("_skills")) return "云端技能";
        }
        return name;
    }

    static String breadcrumb(String path) {
        if (path.equals("/")) return "/";
        StringBuilder out = new StringBuilder();
        int index = 0;
        while (index < path.length()) {
            int end = path.indexOf('/', index + 1);
            if (end < 0) end = path.length();
            if (out.length() > 0) out.append("  /  ");
            String part = path.substring(0, end);
            if (account(part)) out.append(label(part)).append(" 的设备");
            else out.append(label(part));
            index = end;
        }
        return out.toString();
    }
}
