package app.ssmcp.relay;

/** Only local plugin management verbs; IDs are validated, manifest bytes use stdin. */
final class PluginCommand {
    static final int LIMIT=128*1024, OUTPUT_LIMIT=1024*1024;
    private PluginCommand(){}
    static boolean id(String value){
        return value!=null && value.matches("[a-z](?:[a-z0-9-]{0,62}[a-z0-9])?");
    }
    static String build(String action,String id,int inputLength){
        if(inputLength<0||inputLength>LIMIT)throw new IllegalArgumentException("manifest size");
        boolean hasId=id!=null&&!id.isEmpty();
        if(hasId&&!id(id))throw new IllegalArgumentException("plugin ID");
        // All paths are local module-owned paths. Never interpolate manifest content.
        String cli="\"$m/bin/ssmcp\" -F \"$s/config.toml\" plugin ";
        String op;
        boolean input=false;
        switch(action){
            case "list":case "search":case "runtimes":
                if(hasId)throw new IllegalArgumentException("unexpected ID");
                op=action;break;
            case "inspect":
                if(!hasId)throw new IllegalArgumentException("missing ID");
                op="inspect "+id;break;
            case "registry":case "config":
                if(!hasId)throw new IllegalArgumentException("missing ID");
                op=action.equals("config")?"config "+id:"inspect "+id+" --registry";break;
            case "inspect-reviewed":case "registry-reviewed":case "update-preview-reviewed":
                if(!hasId)throw new IllegalArgumentException("missing ID");
                op="inspect "+id+(action.equals("registry-reviewed")?" --registry":action.equals("update-preview-reviewed")?" --update":"")+" --fingerprint";break;
            case "inspect-file-reviewed":
                if(hasId)throw new IllegalArgumentException("unexpected ID");
                input=true;op="inspect --fingerprint -- \"$f\"";break;
            case "disable":case "remove":
                if(!hasId)throw new IllegalArgumentException("missing ID");
                op=action+" "+id;break;
            default:throw new IllegalArgumentException("plugin operation");
        }
        if(input!=(inputLength>0))throw new IllegalArgumentException("manifest required only for reviewed operations");
        String guard=guard();
        if(!input)return guard+"exec "+cli+op+"\n";
        return guard+temporaryManifest()+cli+op+"\n";
    }
    // Every local file preview is a fresh, private 0600 file. A signal or
    // ordinary exit removes it. No manifest field enters a process argument.
    private static String temporaryManifest(){
        return "umask 077\n"+
                "f=$(mktemp \"$s/.plugin-review.XXXXXXXX\") || exit 46\n"+
                "trap 'rm -f \"$f\"' EXIT\n"+
                "trap 'exit 46' HUP INT TERM\n"+
                "chmod 600 \"$f\" || exit 46\n"+
                "[ -f \"$f\" ] && [ ! -L \"$f\" ] && [ \"$(stat -c %u:%a:%h \"$f\")\" = 0:600:1 ] || exit 46\n"+
                "cat > \"$f\" || exit 46\n"+
                "[ \"$(wc -c < \"$f\")\" -le 131072 ] || exit 46\n";
    }
    // Only a new disabled install through the local import path. The core
    // atomically rejects an already installed ID. Recheck the fingerprint
    // of the private file before installation; existing local updates are
    // deliberately not offered until the core provides an atomic file API.
    static String installLocal(String fingerprint,int inputLength){
        if(!fingerprint(fingerprint)||inputLength<=0||inputLength>LIMIT)
            throw new IllegalArgumentException("invalid local review");
        String cli="\"$m/bin/ssmcp\" -F \"$s/config.toml\" plugin ";
        return guard()+temporaryManifest()+
                cli+"inspect --fingerprint -- \"$f\" 2>/dev/null | "+
                "grep -Fx '  \"fingerprint\": \""+fingerprint+"\",' >/dev/null || exit 47\n"+
                cli+"install \"$f\"\n";
    }
    static boolean supportsMutation(boolean modern,String action){
        if("disable".equals(action)||"remove".equals(action))return true;
        return modern&&("install-local".equals(action)||"install-reviewed".equals(action)
            ||"update-reviewed".equals(action)||"enable-exact".equals(action)||"configure-port".equals(action));
    }
    static boolean fingerprint(String value){return value!=null&&value.matches("[a-f0-9]{64}");}
    static String reviewed(String action,String id,String fingerprint){
        if(!id(id)||!fingerprint(fingerprint)||!("install-reviewed".equals(action)||"update-reviewed".equals(action)||"enable-exact".equals(action)))
            throw new IllegalArgumentException("invalid reviewed operation");
        return guard()+"exec \"$m/bin/ssmcp\" -F \"$s/config.toml\" plugin "+action+" "+id+" "+fingerprint+
                ("install-reviewed".equals(action)?"":" --yes")+"\n";
    }
    static String configurePort(String id,int expected,int port){
        if(!"p2mcp".equals(id)||expected<1||expected>65535||port<1||port>65535)
            throw new IllegalArgumentException("invalid typed port");
        return guard()+"exec \"$m/bin/ssmcp\" -F \"$s/config.toml\" plugin configure p2mcp port "+expected+" "+port+"\n";
    }
    private static String guard(){
        return "s=/data/adb/ssmcp\n"+
                "[ -d \"$s\" ] && [ ! -L \"$s\" ] && [ \"$(stat -c %u:%a \"$s\")\" = 0:700 ] || exit 45\n"+
                "[ -f \"$s/config.toml\" ] && [ ! -L \"$s/config.toml\" ] && [ \"$(stat -c %u:%h \"$s/config.toml\")\" = 0:1 ] || exit 45\n"+
                "[ ! -L \"$s/config.toml.lock\" ] && [ ! -L \"$s/config.d\" ] || exit 45\n";
    }
}
