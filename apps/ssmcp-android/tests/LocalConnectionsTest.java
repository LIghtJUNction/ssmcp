package app.ssmcp.relay;
import org.json.JSONObject;
final class LocalConnectionsTest {
    private static void check(boolean condition){if(!condition)throw new AssertionError();}
    private static LocalConnections read(String json)throws Exception{return LocalConnections.read(new JSONObject(json));}
    public static void main(String[] args)throws Exception{
        LocalConnections rows=read("{\"state\":\"partial\",\"connections\":[{\"target\":\"owner@relay-a.example\",\"connected\":true},{\"target\":\"owner@relay-b.example\",\"connected\":false},{\"target\":\"owner@relay-c.example\",\"connected\":true}]}");
        check(rows!=null && rows.online==2 && rows.rows.size()==3 && !rows.rows.get(1).connected);
        check(read("{\"state\":\"connected\",\"connections\":[{\"target\":\"owner@relay-a.example\",\"connected\":true}]}").online==1);
        check(read("{\"state\":\"connecting\",\"connections\":[{\"target\":\"owner@relay-a.example\",\"connected\":false}]}").online==0);
        for(String invalid:new String[]{
            "{\"state\":\"partial\"}",
            "{\"state\":\"connected\",\"connections\":[]}",
            "{\"state\":\"stopped\",\"connections\":[{\"target\":\"a\",\"connected\":true}]}",
            "{\"state\":\"connected\",\"connections\":[{\"target\":\"a\",\"connected\":false}]}",
            "{\"state\":\"partial\",\"connections\":[{\"target\":\"a\",\"connected\":true}]}",
            "{\"state\":\"connecting\",\"connections\":[{\"target\":\"a\",\"connected\":true}]}",
            "{\"state\":\"connected\",\"connections\":[{\"target\":\"a\",\"connected\":\"true\"}]}",
            "{\"state\":\"partial\",\"connections\":[{\"target\":\"a\",\"connected\":true},{\"target\":\"a\",\"connected\":false}]}",
            "{\"state\":\"connected\",\"connections\":[{\"target\":\"a\\u202E\",\"connected\":true}]}"
        })check(read(invalid)==null);
        System.out.println("PASS local connection labels: two independent relays remain online, malformed and legacy status remain unknown");
    }
}
