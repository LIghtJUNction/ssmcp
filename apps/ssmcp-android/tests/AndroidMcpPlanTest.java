package app.ssmcp.relay;
import org.json.*;

/** Pure JSON tests: no su, installation, networking or configuration writes. */
public final class AndroidMcpPlanTest {
    private static void check(boolean ok){if(!ok)throw new AssertionError();}
    private static JSONObject tree() throws Exception {
        return new JSONObject().put("revision","fixture").put("shared",new JSONArray())
                .put("hosts",new JSONArray()).put("resources",new JSONArray());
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
        String original="# comment\n[mounts]\n";
        JSONObject request=AndroidMcpPlan.saveRequest(t,original);
        check(request.getString("original").equals(original));
        String contents=request.getString("contents");
        check(contents.startsWith(original));
        check(contents.contains("[resources.\"/local/android\"]"));
        check(contents.contains("[mounts.\"/android\"]"));
        check(contents.contains("bearer_token_file = \"android-mcp-managed.token\""));
        check(contents.contains("url = \"http://127.0.0.1:17843/mcp\""));
        t.getJSONArray("shared").put(mount("resource:/local/android"));
        t.getJSONArray("resources").put(resource("http",AndroidMcpPlan.HTTP));
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.HTTP);
        check("existing_http".equals(AndroidMcpPlan.configure(t,(action,body)->{throw new AssertionError("no writes");})));
        try{AndroidMcpPlan.saveRequest(t,original);throw new AssertionError();}catch(IllegalArgumentException expected){}
        JSONObject managed=new JSONObject().put("type","streamable-http").put("url",AndroidMcpPlan.HTTP)
                .put("bearer_token_file",AndroidMcpPlan.TOKEN);
        check(AndroidMcpPlan.managed(managed));managed.put("bearer_token_file","other.token");
        check(!AndroidMcpPlan.managed(managed));
        t.getJSONArray("resources").put(0,resource("stdio","/system/bin/su"));
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.CONFLICT);
        t.getJSONArray("resources").put(0,resource("http","https://unrelated.example/mcp"));
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.CONFLICT);
        t=tree();t.getJSONArray("shared").put(mount("/sdcard"));
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.CONFLICT);
        t=tree();t.getJSONArray("resources").put(resource("http",AndroidMcpPlan.HTTP));
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.CONFLICT);
        t=tree();t.getJSONArray("hosts").put(new JSONObject().put("mounts",new JSONArray().put(mount("/sdcard"))));
        check(AndroidMcpPlan.inspect(t)==AndroidMcpPlan.State.CONFLICT);
        System.out.println("PASS HTTP plan, managed token, retries, conflicts and restricted stdio refusal");
    }
}
