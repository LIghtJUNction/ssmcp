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
        boolean input=false, compare=false;
        switch(action){
            case "list":case "search":case "runtimes":
                if(hasId)throw new IllegalArgumentException("unexpected ID");
                op=action;break;
            case "inspect":
                if(!hasId)throw new IllegalArgumentException("missing ID");
                op="inspect "+id;break;
            case "registry":case "update-preview":case "config":
                if(!hasId)throw new IllegalArgumentException("missing ID");
                op=action.equals("config")?"config "+id:
                    "inspect "+id+(action.equals("registry")?" --registry":" --update");break;
            case "inspect-reviewed":case "registry-reviewed":case "update-preview-reviewed":
                if(!hasId)throw new IllegalArgumentException("missing ID");
                op="inspect "+id+(action.equals("registry-reviewed")?" --registry":action.equals("update-preview-reviewed")?" --update":"")+" --fingerprint";break;
            case "inspect-file":case "inspect-file-reviewed":
                if(hasId)throw new IllegalArgumentException("unexpected ID");
                input=true;op=action.equals("inspect-file-reviewed")?"inspect --fingerprint -- \"$f\"":"inspect \"$f\"";break;
            case "install":
                if(hasId)throw new IllegalArgumentException("unexpected ID");
                input=true;op="install \"$f\"";break;
            case "update":
                if(!hasId)throw new IllegalArgumentException("missing ID");
                input=true;op="update "+id+" \"$f\" --yes";break;
            case "enable":
                if(!hasId)throw new IllegalArgumentException("missing ID");
                input=true;compare=true;op="enable "+id+" --yes";break;
            case "disable":case "remove":
                if(!hasId)throw new IllegalArgumentException("missing ID");
                op=action+" "+id;break;
            default:throw new IllegalArgumentException("plugin operation");
        }
        if(input!=(inputLength>0))throw new IllegalArgumentException("manifest required only for reviewed operations");
        String guard=guard();
        if(!input)return guard+"exec "+cli+op+"\n";
        // CLI accepts a reviewed local manifest. Store it only temporarily in
        // the module private directory, never in config.d or an external path.
        String temp="umask 077\n"+
                "f=$(mktemp \"$s/.plugin-review.XXXXXXXX\") || exit 46\n"+
                "trap 'rm -f \"$f\"' EXIT\n"+
                "cat > \"$f\" || exit 46\n"+
                "[ \"$(wc -c < \"$f\")\" -le 131072 ] || exit 46\n";
        // The legacy CLI comparison remains for old modules only. Current
        // enable-exact performs the authoritative comparison under CLI lock.
        String verify=compare?"current=$("+cli+"inspect "+id+") || exit 46\n"+
                "printf '%s\\n' \"$current\" | cmp -s - \"$f\" || exit 47\n":"";
        return guard+temp+verify+cli+op+"\n";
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
