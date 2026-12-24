package app.ssmcp.relay;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONObject;

/** Display-only interpretation of the existing local module status response. */
final class LocalConnections {
    final List<Row> rows;
    final int online;
    private LocalConnections(List<Row> rows,int online){
        this.rows=Collections.unmodifiableList(rows);this.online=online;
    }
    static final class Row {
        final String target;
        final boolean connected;
        Row(String target,boolean connected){this.target=target;this.connected=connected;}
    }
    static LocalConnections read(JSONObject status){
        if(status==null)return null;
        JSONArray entries=status.optJSONArray("connections");
        if(entries==null || entries.length()==0 || entries.length()>64)return null;
        String state=status.optString("state");
        if(!state.equals("connected") && !state.equals("partial") && !state.equals("connecting"))return null;
        List<Row> rows=new ArrayList<>();
        HashSet<String> seen=new HashSet<>();
        int online=0;
        for(int i=0;i<entries.length();i++){
            JSONObject entry=entries.optJSONObject(i);
            if(entry==null)return null;
            Object raw=entry.opt("target"), active=entry.opt("connected");
            if(!(raw instanceof String)||!(active instanceof Boolean))return null;
            String target=(String)raw;
            if(target.isEmpty()||target.length()>256||!seen.add(target)||
                    target.codePoints().anyMatch(c->Character.isISOControl(c)||Character.getType(c)==Character.FORMAT))return null;
            boolean connected=(Boolean)active;
            if(connected)online++;
            rows.add(new Row(target,connected));
        }
        if(state.equals("connected") && online!=rows.size() ||
                state.equals("partial") && (online==0 || online==rows.size()) ||
                state.equals("connecting") && online!=0)return null;
        return new LocalConnections(rows,online);
    }
}
