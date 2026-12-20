package app.ssmcp.relay;

import java.io.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import org.json.JSONObject;

/** Explicit local Root operation; no arbitrary relay program, port or path. */
final class AndroidMcpService {
    private static final byte[] EMPTY=new byte[0];
    private static final String GUARD=ModuleControl.CHECK+
        "s=/data/adb/ssmcp\n"+
        "[ -d \"$s\" ] && [ ! -L \"$s\" ] && [ \"$(stat -c %u:%a \"$s\")\" = 0:700 ] || exit 45\n"+
        "f=$s/"+AndroidMcpPlan.TOKEN+"\n"+
        "[ ! -L \"$f\" ] || exit 45\n"+
        "umask 077\n";
    private static final String TOKEN_CHECK=
        "[ -f \"$f\" ] && [ \"$(stat -c %u:%a:%h \"$f\")\" = 0:600:1 ] || exit 45\n"+
        "v=$(cat \"$f\") || exit 45\n"+
        "[ \"${#v}\" = 64 ] || exit 45\n"+
        "case \"$v\" in *[!0123456789abcdef]*) exit 45;; esac\n";
    private static final String TOKEN_NEW=
        "if [ ! -e \"$f\" ]; then\n"+
        " v=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \\n') || exit 45\n"+
        " [ \"${#v}\" = 64 ] || exit 45\n"+
        " (set -C; printf '%s\\n' \"$v\" > \"$f\") || [ -f \"$f\" ] || exit 45\n"+
        "fi\n";
    private static String quote(String text){return "'"+text.replace("'","'\"'\"'")+"'";}
    private static final String LAUNCH=GUARD+TOKEN_CHECK+
        "MODDIR=$m; SSMCP_STATE=$s; . \"$m/state.sh\"\n"+
        "lock=$s/android-mcp-managed.lock; pidfile=$s/android-mcp-managed.pid\n"+
        "[ ! -L \"$lock\" ] && [ ! -L \"$pidfile\" ] || exit 45\n"+
        "exec 8>>\"$lock\"; ssmcp_lock 8 || exit 46\n"+
        "if [ -f \"$pidfile\" ]; then\n"+
        " IFS=' ' read -r pid started <\"$pidfile\" || pid=\n"+
        " case \"$pid\" in ''|*[!0-9]*|0|1) ;; *) [ -n \"$started\" ] && [ \"$(ssmcp_process_start \"$pid\" 2>/dev/null)\" = \"$started\" ] && exit 0;; esac\n"+
        "fi\n"+
        "[ -n \"$BOOTCLASSPATH\" ] && [ -n \"$ANDROID_ART_ROOT\" ] || exit 47\n"+
        "[ \"$(/system/bin/su 2000 -c '/system/bin/id -u')\" = 2000 ] || exit 47\n"+
        "nohup /system/bin/su -p 2000 -c "+quote(AndroidMcpPlan.LAUNCH)+" <\"$f\" >/dev/null 2>&1 8>&- &\n"+
        "pid=$!; started=$(ssmcp_process_start \"$pid\") || exit 47\n"+
        "printf '%s %s\\n' \"$pid\" \"$started\" >\"$pidfile\"\n";
    private static String token(boolean create){
        ModuleControl.Raw r=ModuleControl.raw(GUARD+(create?TOKEN_NEW:"")+TOKEN_CHECK+"printf '%s' \"$v\"\n",EMPTY,128);
        return r.ok()&&r.output.matches("[0-9a-f]{64}")?r.output:null;
    }
    private static boolean listener(){
        try(Socket s=new Socket()){s.connect(new InetSocketAddress("127.0.0.1",17843),400);return true;}
        catch(IOException absent){return false;}
    }
    static boolean probe(String token){
        try(Socket s=new Socket()){
            s.connect(new InetSocketAddress("127.0.0.1",17843),600);s.setSoTimeout(2000);
            String body="{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-03-26\",\"capabilities\":{},\"clientInfo\":{\"name\":\"SSMCP setup\",\"version\":\"1\"}}}";
            byte[] payload=body.getBytes(StandardCharsets.UTF_8);
            OutputStream out=s.getOutputStream();
            String header="POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:17843\r\nAuthorization: Bearer "+token+
                    "\r\nContent-Type: application/json\r\nAccept: application/json\r\nConnection: close\r\nContent-Length: "+payload.length+"\r\n\r\n";
            out.write(header.getBytes(StandardCharsets.US_ASCII));out.write(payload);out.flush();
            ByteArrayOutputStream data=new ByteArrayOutputStream();
            byte[] block=new byte[1024];
            for(int n;(n=s.getInputStream().read(block))!=-1;){
                if(data.size()+n>16384)return false;
                data.write(block,0,n);
            }
            String reply=data.toString("UTF-8");
            int split=reply.indexOf("\r\n\r\n");
            if(split<0 || !reply.startsWith("HTTP/1.1 200 "))return false;
            JSONObject json=new JSONObject(reply.substring(split+4));
            return "android-mcp".equals(json.getJSONObject("result").getJSONObject("serverInfo").getString("name"));
        }catch(Exception unavailable){return false;}
    }
    static synchronized String ensure(){
        // Never use an unrelated listener or send a newly generated credential to it.
        String token=token(false);
        if(listener())return token!=null&&probe(token)?"ready":"port_in_use";
        if(token==null)token=token(true);
        if(token==null)return "config";
        ModuleControl.Raw started=ModuleControl.rawAndroid(LAUNCH,EMPTY,8192);
        if(!started.ok())return "shell";
        for(int attempt=0;attempt<20;attempt++){
            if(probe(token))return "ready";
            try{Thread.sleep(500);}catch(InterruptedException e){Thread.currentThread().interrupt();return "config";}
        }
        return "service_start";
    }
}
