package app.ssmcp.relay;

import org.json.JSONObject;
import java.time.Instant;
import java.time.ZoneOffset;
import java.time.format.DateTimeFormatter;
import java.util.Iterator;
import java.util.Locale;

/** Rendering helpers for a bounded, local-only meter. Missing data is unknown. */
final class TrafficView {
    private TrafficView(){}
    static JSONObject valid(JSONObject value){
        if(value==null || value.optInt("version")!=1 || !"publisher_relay_ws_binary_payload".equals(value.optString("scope")) || !"UTC".equals(value.optString("timezone")))return null;
        if(!value.optString("month").matches("[0-9]{4}-(0[1-9]|1[0-2])") || value.optLong("first_seen",0)<=0 || value.optLong("updated_at",0)<value.optLong("first_seen",0))return null;
        JSONObject total=value.optJSONObject("total"), relays=value.optJSONObject("relays");
        if(!counts(total) || relays==null || relays.length()>65)return null;
        Iterator<String> names=relays.keys();long up=0,down=0;
        while(names.hasNext()){
            String n=names.next();JSONObject r=relays.optJSONObject(n);
            if(n.length()>256 || n.codePoints().anyMatch(Character::isISOControl) || !counts(r))return null;
            try{up=Math.addExact(up,r.optLong("upload"));down=Math.addExact(down,r.optLong("download"));}catch(ArithmeticException e){return null;}
        }
        return up==total.optLong("upload") && down==total.optLong("download")?value:null;
    }
    private static boolean counts(JSONObject v){return v!=null && v.optLong("upload",-1)>=0 && v.optLong("download",-1)>=0;}
    static String bytes(long n){
        if(n<1000)return n+" B";
        String[] units={"KB","MB","GB","TB","PB","EB"};double value=n/1000.0;int i=0;
        while(value>=1000 && i<units.length-1){value/=1000;i++;}
        return String.format(Locale.ROOT,"%.2f %s",value,units[i]);
    }
    static String combined(JSONObject v){try{return bytes(Math.addExact(v.optLong("upload"),v.optLong("download")));}catch(ArithmeticException e){return "—";}}
    static String direction(JSONObject v,String up,String down){return "↑ "+up+" "+bytes(v.optLong("upload"))+"  ·  ↓ "+down+" "+bytes(v.optLong("download"));}
    static String date(long sec){try{return DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm",Locale.ROOT).withZone(ZoneOffset.UTC).format(Instant.ofEpochSecond(sec));}catch(Exception e){return "—";}}
}
