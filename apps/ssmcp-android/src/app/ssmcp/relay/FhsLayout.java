package app.ssmcp.relay;

import java.io.IOException;
import java.util.HashSet;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONObject;

/** Exact read-only projection capability. Client display paths never become legacy commands. */
final class FhsLayout {
    private FhsLayout() {}
    static boolean version(JSONObject object,String key,int expected) {
        Object value=object.opt(key);
        return value instanceof Number && ((Number)value).doubleValue()==expected;
    }
    private static Set<String> words(JSONArray items) throws IOException {
        if(items==null)throw invalid();
        Set<String> result=new HashSet<>();
        for(int i=0;i<items.length();i++){
            Object item=items.opt(i);
            if(!(item instanceof String)||!result.add((String)item))throw invalid();
        }
        return result;
    }
    private static IOException invalid(){
        return new IOException("中继返回无效的目录布局能力 / Invalid relay layout capability");
    }
    /** False means a truthful legacy/partial contract, not a transport error. */
    static boolean full(JSONObject contract) throws IOException {
        if(contract==null||!version(contract,"schema",1)||!"legacy".equals(contract.optString("active"))
                ||!words(contract.optJSONArray("supported")).contains("legacy"))throw invalid();
        if(!contract.has("read_only_projection"))return false;
        JSONObject p=contract.optJSONObject("read_only_projection");
        if(p==null||!version(p,"schema",2)||!"layout read".equals(p.optString("envelope"))
                ||!(p.opt("mount_read_only") instanceof Boolean)
                ||!words(p.optJSONArray("views")).contains("fhs"))throw invalid();
        Set<String> ops=words(p.optJSONArray("operations"));
        if(!ops.contains("ls")||!ops.contains("stat"))throw invalid();
        if(Boolean.TRUE.equals(p.opt("mount_read_only"))&&!ops.contains("read"))throw invalid();
        // Partial projection cannot list the synthetic root in this server version.
        return Boolean.TRUE.equals(p.opt("mount_read_only"))&&ops.contains("read");
    }
    static boolean explicitLegacyError(String text){
        String value=text.trim();
        return value.equalsIgnoreCase("unknown command; run help")||value.equalsIgnoreCase("unknown command");
    }
    static long nonnegativeInteger(JSONObject object,String key) throws IOException {
        Object value=object.opt(key);
        if(!(value instanceof Number)||!value.toString().matches("[0-9]+"))throw invalid();
        try{return Long.parseLong(value.toString());}catch(NumberFormatException bad){throw invalid();}
    }
    static boolean listMode(String mode){return "list".equals(mode)||"fhs-list".equals(mode);}
    static boolean fileMode(String mode){return "file".equals(mode)||"fhs-file".equals(mode);}
    static boolean projected(String mode){return "fhs-list".equals(mode)||"fhs-file".equals(mode);}
    static boolean manualLegacyRoot(String mode,int slot){return projected(mode)||("home".equals(mode)&&slot==0);}
    static String child(String parent,String name) throws IOException {
        if(name.isEmpty()||name.equals(".")||name.equals("..")||name.indexOf('/')>=0
                ||name.indexOf('\\')>=0||name.indexOf(0)>=0||name.getBytes(java.nio.charset.StandardCharsets.UTF_8).length>255
                ||name.codePoints().anyMatch(c->Character.isISOControl(c)||(c>=0x202a&&c<=0x202e)||(c>=0x2066&&c<=0x2069)))throw invalid();
        String path=("/".equals(parent)?"/":parent+"/")+name;
        if(path.length()>4096)throw invalid();
        return path;
    }
}
