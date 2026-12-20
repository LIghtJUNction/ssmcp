package app.ssmcp.relay;

import org.json.*;

/** Fixed resource and mount, never replace a user's existing mapping. */
final class AndroidMcpPlan {
    static final String PACKAGE="io.github.lightjunction.androidmcp.core";
    static final String RESOURCE="/local/android", MOUNT="/android", SU="/system/bin/su";
    static final String HTTP="http://127.0.0.1:17843/mcp";
    static final String LAUNCH="apk=$(/system/bin/pm path "+PACKAGE+" | /system/bin/sed -n 's/^package://p' | /system/bin/head -n 1); "+
            "[ -n \"$apk\" ] && [ -f \"$apk\" ] || exit 1; "+
            "CLASSPATH=\"$apk\" exec /system/bin/app_process /system/bin "+PACKAGE+".Main";
    static final String[] ARGS={"2000","-c",LAUNCH};
    enum State { NEW, HTTP, STDIO, CONFLICT }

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
        String transport=resource.optString("transport"),source=resource.optString("source");
        if("http".equals(transport) && HTTP.equals(source))return State.HTTP;
        if("stdio".equals(transport) && SU.equals(source))return State.STDIO;
        return State.CONFLICT;
    }
    static boolean matchesStdio(JSONObject resource) throws JSONException {
        if(!SU.equals(resource.optString("command")))return false;
        JSONArray args=resource.optJSONArray("args");
        if(args==null || args.length()!=ARGS.length)return false;
        for(int i=0;i<ARGS.length;i++)if(!ARGS[i].equals(args.getString(i)))return false;
        return true;
    }
    static JSONObject request(JSONObject tree) throws JSONException {
        if(inspect(tree)!=State.NEW || !tree.getJSONObject("capabilities").optBoolean("atomic_resource_mount"))
            throw new IllegalArgumentException("conflicting or unsupported config");
        return new JSONObject().put("revision",tree.getString("revision")).put("path",RESOURCE)
                .put("transport","stdio").put("source",SU).put("args",new JSONArray(java.util.Arrays.asList(ARGS)))
                .put("mount",new JSONObject().put("path",MOUNT).put("mode","0700"));
    }
}
