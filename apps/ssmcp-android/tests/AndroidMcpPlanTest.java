package app.ssmcp.relay;

import org.json.*;

/** Pure JSON tests; no su, installation, networking or configuration writes. */
public final class AndroidMcpPlanTest {
    private static void check(boolean ok){if(!ok)throw new AssertionError();}
    private static JSONObject tree() throws Exception {
        return new JSONObject().put("revision","fixture").put("shared",new JSONArray())
                .put("hosts",new JSONArray()).put("resources",new JSONArray())
                .put("capabilities",new JSONObject().put("atomic_resource_mount",true));
    }
    private static JSONObject resource(String transport,String source) throws Exception {
        return new JSONObject().put("path",AndroidMcpPlan.RESOURCE).put("transport",transport)
                .put("source",source).put("registered",true);
    }
    private static JSONObject mount(String source)throws Exception {
        return new JSONObject().put("path",AndroidMcpPlan.MOUNT).put("source",source);
    }
    public static void main(String[] args)throws Exception{
        JSONObject t=tree();
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.NEW);
        JSONObject request=AndroidMcpPlan.request(t);
        check(request.getString("revision").equals("fixture"));
        check(request.getJSONObject("mount").getString("mode").equals("0700"));
        check(request.getJSONArray("args").getString(0).equals("2000"));
        t.getJSONArray("shared").put(mount("resource:/local/android"));
        t.getJSONArray("resources").put(resource("http",AndroidMcpPlan.HTTP));
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.HTTP);
        try{AndroidMcpPlan.request(t);throw new AssertionError();}catch(IllegalArgumentException expected){}
        t.getJSONArray("resources").put(0,resource("stdio",AndroidMcpPlan.SU));
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.STDIO);
        JSONObject declaration=new JSONObject().put("command",AndroidMcpPlan.SU)
                .put("args",request.getJSONArray("args"));
        check(AndroidMcpPlan.matchesStdio(declaration));
        declaration.put("args",new JSONArray().put("0"));
        check(!AndroidMcpPlan.matchesStdio(declaration));
        t.getJSONArray("resources").put(0,resource("http","https://unrelated.example/mcp"));
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.CONFLICT);
        t=tree();t.getJSONArray("shared").put(mount("/sdcard"));
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.CONFLICT);
        t=tree();t.getJSONArray("resources").put(resource("http",AndroidMcpPlan.HTTP));
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.CONFLICT);
        t=tree();t.getJSONArray("hosts").put(new JSONObject().put("mounts",new JSONArray().put(mount("/sdcard"))));
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.CONFLICT);
        t=tree();t.getJSONObject("capabilities").put("atomic_resource_mount",false);
        try{AndroidMcpPlan.request(t);throw new AssertionError();}catch(IllegalArgumentException expected){}
        System.out.println("PASS new config, idempotent HTTP/stdio, command validation, conflicting mounts, unsupported atomic edit");
    }
}
