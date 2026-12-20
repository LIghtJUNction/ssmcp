package app.ssmcp.relay;

import org.json.*;

/** Fixed local HTTP resource and mount; never replace a user's existing mapping. */
final class AndroidMcpPlan {
    static final String PACKAGE="io.github.lightjunction.androidmcp.core";
    static final String RESOURCE="/local/android", MOUNT="/android", TOKEN="android-mcp-managed.token";
    static final String HTTP="http://127.0.0.1:17843/mcp";
    static final String LAUNCH="apk=$(/system/bin/pm path "+PACKAGE+" | /system/bin/sed -n 's/^package://p' | /system/bin/head -n 1); "+
            "[ -n \"$apk\" ] && [ -f \"$apk\" ] || exit 1; "+
            "CLASSPATH=\"$apk\" exec /system/bin/app_process /system/bin "+PACKAGE+".Main --http";
    enum State { NEW, HTTP, CONFLICT }

    private static JSONObject at(JSONArray rows,String path) throws JSONException {
        for(int i=0;i<rows.length();i++){
            JSONObject row=rows.getJSONObject(i);
            if(path.equals(row.optString("path")))return row;
        }
        return null;
    }
    static State inspect(JSONObject tree) throws JSONException {
        JSONObject mount=at(tree.getJSONArray("shared"),MOUNT);
        JSONObject resource=at(tree.getJSONArray("resources"),RESOURCE);
        JSONArray hosts=tree.getJSONArray("hosts");
        for(int i=0;i<hosts.length();i++)
            if(at(hosts.getJSONObject(i).getJSONArray("mounts"),MOUNT)!=null)return State.CONFLICT;
        if(mount==null && resource==null)return State.NEW;
        if(mount==null || resource==null || !resource.optBoolean("registered") ||
                !("resource:"+RESOURCE).equals(mount.optString("source")))return State.CONFLICT;
        if("http".equals(resource.optString("transport")) && HTTP.equals(resource.optString("source")))return State.HTTP;
        return State.CONFLICT;
    }
    static boolean managed(JSONObject resource){
        return "streamable-http".equals(resource.optString("type")) &&
                HTTP.equals(resource.optString("url")) && TOKEN.equals(resource.optString("bearer_token_file"));
    }
    private static String toml(String value){
        return "\""+value.replace("\\","\\\\").replace("\"","\\\"")+"\"";
    }
    static JSONObject saveRequest(JSONObject before,String original) throws JSONException {
        if(inspect(before)!=State.NEW)throw new IllegalArgumentException("conflicting config");
        // Config save accepts older and newer core releases. The new resource
        // needs a private bearer token file as well as an atomic mount.
        String next=original+"\n\n[resources."+toml(RESOURCE)+"]\ntype = \"streamable-http\"\nurl = "+
                toml(HTTP)+"\nbearer_token_file = "+toml(TOKEN)+"\n\n[mounts."+toml(MOUNT)+
                "]\nsource = "+toml("resource:"+RESOURCE)+"\nmode = \"0700\"\n";
        return new JSONObject().put("original",original).put("contents",next);
    }
    @FunctionalInterface interface Runner {
        // null means the command failed; success may produce an empty string.
        String call(String operation,String request) throws Exception;
    }
    static JSONObject tree(Runner runner) throws Exception {
        String output=runner.call("tree","");
        if(output==null)throw new java.io.IOException("config");
        return new JSONObject(output);
    }
    static boolean managed(Runner runner) throws Exception {
        String declaration=runner.call("get /resources/~1local~1android","");
        return declaration!=null && managed(new JSONObject(declaration));
    }
    static String configure(JSONObject before,Runner runner) throws Exception {
        State state=inspect(before);
        if(state==State.CONFLICT)return "conflict";
        if(state==State.HTTP)return "existing_http";
        String raw=runner.call("read","");
        if(raw==null)return "config";
        Object parsed=new JSONTokener(raw).nextValue();
        if(!(parsed instanceof String))return "config";
        String original=(String)parsed;
        JSONObject current=tree(runner);
        if(!before.getString("revision").equals(current.getString("revision")) || inspect(current)!=State.NEW)
            return "config_changed";
        JSONObject update=saveRequest(current,original);
        if(runner.call("save",update.toString())==null)return "config_changed";
        boolean verified=false;
        try{verified=inspect(tree(runner))==State.HTTP && managed(runner);}
        catch(Exception ignored){}
        if(verified)return "configured";
        // Revert only our exact document if post-validation failed, never
        // overwrite another editor's subsequent changes.
        try{
            runner.call("save",new JSONObject().put("original",update.getString("contents"))
                    .put("contents",original).toString());
        }catch(Exception ignored){}
        return "config_changed";
    }
}
