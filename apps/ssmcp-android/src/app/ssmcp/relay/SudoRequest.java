package app.ssmcp.relay;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.Locale;
import org.json.*;

/** A local, one-shot request. The intent identifies a file, never the command to run. */
final class SudoRequest {
    final String mode,command;
    private final String id,digest;

    private SudoRequest(String id,String mode,String command,String digest){
        this.id=id;this.mode=mode;this.command=command;this.digest=digest;
    }

    static boolean valid(String id,String mode){
        return id!=null && id.matches("[0-9a-f]{32}") &&
                ("biometric".equals(mode)||"credential".equals(mode)||"device".equals(mode));
    }
    private static String check(String id,String mode){
        if(!valid(id,mode))throw new IllegalArgumentException();
        return "export PATH=/system/bin:/system/xbin\n"+
                "cd /data/adb/ssmcp/run || exit 1\n"+
                "base="+id+"\n"+
                "test \"$(id -u)\" = 0 && test \"$(stat -c %u:%a .)\" = 0:700 && "+
                "test -f \"$base.json\" && test ! -L \"$base.json\" && "+
                "test \"$(stat -c %u:%a \"$base.json\")\" = 0:600 && "+
                "test ! -e \"$base.reply\" || exit 1\n";
    }
    static String readCommand(String id,String mode){
        return check(id,mode)+"cat \"$base.json\"\n";
    }
    String replyCommand(boolean approve){
        // Only a validated nonce, a digest and a constant decision enter the shell.
        return check(id,mode)+
                "umask 077\nset -C\ntmp=\"$base.reply.$$\"\n"+
                "printf '%s\\n' "+(approve?"approved":"denied")+" > \"$tmp\" || exit 1\n"+
                "trap 'rm -f \"$tmp\"' EXIT\n"+
                "test \"$(sha256sum < \"$base.json\" | cut -d' ' -f1)\" = "+digest+" || exit 1\n"+
                "ln \"$tmp\" \"$base.reply\"\n";
    }
    static SudoRequest parse(String id,String mode,String raw){
        if(!valid(id,mode) || raw==null || raw.length()>32768)return null;
        try{
            JSONObject data=new JSONObject(raw);
            if(!mode.equals(data.opt("mode")))return null;
            JSONArray argv=data.getJSONArray("argv");
            if(argv.length()==0)return null;
            StringBuilder command=new StringBuilder();
            for(int i=0;i<argv.length();i++){
                Object arg=argv.get(i);
                if(!(arg instanceof String) || (i==0 && ((String)arg).isEmpty())
                        || ((String)arg).indexOf('\0')>=0)return null;
                if(i>0)command.append(' ');
                quote(command,(String)arg);
            }
            byte[] hash=MessageDigest.getInstance("SHA-256").digest(raw.getBytes(StandardCharsets.UTF_8));
            StringBuilder digest=new StringBuilder();
            for(byte b:hash)digest.append(String.format(Locale.ROOT,"%02x",b&255));
            return new SudoRequest(id,mode,command.toString(),digest.toString());
        }catch(JSONException e){return null;}
        catch(NoSuchAlgorithmException e){throw new AssertionError(e);}
    }

    // Preserve argument boundaries. Never render control or direction override characters.
    private static void quote(StringBuilder out,String arg){
        out.append('"');
        for(int i=0;i<arg.length();i++){
            char c=arg.charAt(i);
            if(c=='"'||c=='\\')out.append('\\').append(c);
            else if(Character.isISOControl(c)||Character.getType(c)==Character.FORMAT||c=='\u2028'||c=='\u2029')
                out.append(String.format(Locale.ROOT,"\\u%04x",(int)c));
            else out.append(c);
        }
        out.append('"');
    }
}
