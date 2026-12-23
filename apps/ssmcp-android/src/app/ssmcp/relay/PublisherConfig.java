package app.ssmcp.relay;

import java.util.*;
import java.util.regex.*;

/** Portable TOML subset shared between the editor and the isolated publisher.
 * Build a canonical document so arbitrary hosts or executable mounts never
 * cross the service boundary as text. Relative directories live in the app.
 */
public final class PublisherConfig {
    public static final String HOSTNAME = "${HOSTNAME}";
    private static final String NAME="[A-Za-z0-9_][A-Za-z0-9_.-]{0,63}";
    private static final Pattern DEVICE=Pattern.compile("publisher_name\\s*=\\s*\"("+NAME+"|"+Pattern.quote(HOSTNAME)+")\"");
    private static final Pattern MOUNT=Pattern.compile("\"/("+NAME+")\"\\s*=\\s*\\{\\s*source\\s*=\\s*\"(shared|inbox|notes)\"\\s*,\\s*mode\\s*=\\s*\"(0555|0755|0700|0500)\"\\s*\\}");
    public final String device, document;
    public final int count;
    private PublisherConfig(String name,String text,int mounts) { device=name;document=text;count=mounts; }

    public static String entry(String alias,String source,String mode) {
        return "\"/"+alias+"\" = { source = \""+source+"\", mode = \""+mode+"\" }";
    }

    public static String template(String name) {
        return "publisher_name = \""+name+"\"\n\n[mounts]\n"+entry("files","shared","0755")+"\n";
    }

    public static PublisherConfig parse(String input) {
        if(input==null || input.length()>16384) throw new IllegalArgumentException("0");
        String name=null;
        boolean mounts=false;
        LinkedHashMap<String,String> rows=new LinkedHashMap<>();
        int line=0;
        for(String s:input.split("\n",-1)) {
            line++;
            int i=s.indexOf('#');
            s=(i<0?s:s.substring(0,i)).trim();
            if(s.isEmpty())continue;
            Matcher a=DEVICE.matcher(s),m=MOUNT.matcher(s);
            if(name==null && a.matches() && !a.group(1).equals("default")) {
                name=a.group(1);
            } else if(!mounts && name!=null && s.equals("[mounts]")) {
                mounts=true;
            } else if(mounts && m.matches() && !rows.containsKey(m.group(1)) &&
                    !m.group(1).startsWith("_") && !"AGENTS.md".equals(m.group(1))) {
                rows.put(m.group(1),entry(m.group(1),m.group(2),m.group(3)));
            } else throw new IllegalArgumentException(String.valueOf(line));
        }
        if(rows.isEmpty())throw new IllegalArgumentException(String.valueOf(line));
        return new PublisherConfig(name,"publisher_name = \""+name+"\"\n\n[mounts]\n"+
                String.join("\n",rows.values())+"\n",rows.size());
    }

    /** Only fixed supported flags may cross the companion command boundary. */
    public static String loginFlag(String mode) {
        if(mode==null || "device-code".equals(mode))return "--device-code";
        if("mobile".equals(mode))return "--mobile";
        if("oauth".equals(mode))return "--browser";
        throw new IllegalArgumentException("Invalid publisher sign-in mode");
    }

    public static String target(String account,String host) {
        if(account==null || host==null || !account.matches("[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}") ||
                !host.matches("[A-Za-z0-9_][A-Za-z0-9_.-]{0,252}|\\[[A-Fa-f0-9:]+\\]"))
            throw new IllegalArgumentException();
        return account+"@"+host;
    }
    public String runtime(String account,String host,int port) {
        if(port<1 || port>65535)throw new IllegalArgumentException();
        return document+"\n[hosts.\""+target(account,host)+"\"]\nserver_port = "+port+"\n";
    }
}
