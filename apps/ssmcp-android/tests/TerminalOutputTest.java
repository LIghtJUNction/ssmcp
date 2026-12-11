package app.ssmcp.relay;

import org.json.JSONArray;
import org.json.JSONObject;

public final class TerminalOutputTest {
    static JSONObject content(String value) throws Exception {
        return new JSONObject().put("content", new JSONArray().put(new JSONObject().put("type","text").put("text", value)));
    }

    static JSONObject result(JSONObject data) throws Exception {
        return content(data.toString()).put("structuredContent", data);
    }

    static void check(String command, JSONObject reply, String expected) {
        String actual = TerminalOutput.render(reply, command);
        if (!expected.equals(actual)) throw new AssertionError(command + " got [" + actual + "] expected [" + expected + "]");
    }

    public static void main(String[] args) throws Exception {
        JSONObject listing = new JSONObject().put("kind","directory").put("path","/").put("entries",new JSONArray()
                .put(new JSONObject().put("name","bash").put("kind","file").put("mode","0500").put("size",2345))
                .put(new JSONObject().put("name","transfers").put("kind","directory"))
                .put(new JSONObject().put("path","/AGENTS.md"))
                .put(new JSONObject().put("name","文 件\n2"))
                .put(new JSONObject().put("name","_hosts").put("kind","directory")));
        String expected = "bash\ntransfers/\nAGENTS.md\n文 件\\n2\n_hosts/";
        check("ls", result(listing), expected);
        check(" ls /", content(listing.toString()), expected);
        check("ls", content(expected), expected);
        check("ls /empty", result(new JSONObject().put("entries", new JSONArray())), "");
        JSONObject file = new JSONObject().put("path","/bin/bash").put("kind","file").put("mode","0500").put("size",32);
        check("ls /bin/bash", result(file), "bash");
        check("stat /bin/bash", result(file), "0500  file  32  /bin/bash");
        check("pwd", result(new JSONObject().put("cwd","/home").put("root","/")), "/home");
        check("write {}", result(new JSONObject().put("status","written").put("path","/a")), "written /a");
        String json = listing.toString();
        check("read /a",result(new JSONObject().put("path","/a").put("text",json)),json);
        check("read /a",content(json),json);
        check("",content(json),json);
        JSONObject process = new JSONObject().put("stdout",json).put("stderr","").put("exitCode",0);
        check("exec /bash", result(process), json);
        check("", result(process.put("stdout","")), "");
        check("", result(process.put("stdout","a\n\nb\n").put("stderr","warn\n")), "a\n\nb\nwarn\n");
        check("", result(process.put("exitCode",2)).put("isError",true), "a\n\nb\nwarn\n[exit 2]");
        check("ls",content("file not found").put("isError",true), "file not found");
        check("ls",content("line one\n").append("content",new JSONObject().put("type","text").put("text","two")),"line one\ntwo");
        System.out.println("PASS terminal listings, file text, stdout, errors and old relays");
    }
}
