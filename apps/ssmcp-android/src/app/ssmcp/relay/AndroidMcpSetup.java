package app.ssmcp.relay;

import android.content.Context;
import android.content.pm.*;
import android.os.Build;
import org.json.JSONObject;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;

/** Local, explicitly authorized setup. No relay-supplied package or shell input. */
final class AndroidMcpSetup {
    // Pinned, signed upstream release. Reuse newer trusted installs; do not downgrade.
    static final String VERSION="1.21.16";
    static final long CODE=73;
    static final int SIZE=1315952;
    static final String SHA="bab63cefb5929b7687a1dad990e05918284ac458d33178d4bafeb6383e25632d";
    static final String CERT="8d036613e3147956916b83ceaebfd6a20707849556adf4f55d77c682d2e42afb";
    static final String URL="https://github.com/LIghtJUNction/android-mcp/releases/download/v"+VERSION+"/android-mcp-"+VERSION+".apk";
    private static final byte[] EMPTY=new byte[0];
    private static String sha(byte[] bytes) throws Exception {
        StringBuilder out=new StringBuilder();
        for(byte b:MessageDigest.getInstance("SHA-256").digest(bytes))
            out.append(String.format(java.util.Locale.ROOT,"%02x",b&255));
        return out.toString();
    }
    private static boolean trusted(PackageInfo info) throws Exception {
        if(info==null || !AndroidMcpPlan.PACKAGE.equals(info.packageName))return false;
        byte[] signing=Updates.signer(info);
        return signing!=null && CERT.equals(sha(signing));
    }
    private static PackageInfo installed(Context c) throws Exception {
        try{return c.getPackageManager().getPackageInfo(AndroidMcpPlan.PACKAGE,PackageManager.GET_SIGNING_CERTIFICATES);}
        catch(PackageManager.NameNotFoundException e){return null;}
    }
    private static final AndroidMcpPlan.Runner CONFIG=(action,request)->{
        ModuleControl.Raw reply=ModuleControl.config(action,request.getBytes(StandardCharsets.UTF_8));
        return reply.ok()?reply.output:null;
    };
    static String setup(Context c) throws Exception {
        if(Build.VERSION.SDK_INT<31 || android.os.Process.myUid()/100000!=0)return "unsupported";
        JSONObject before=AndroidMcpPlan.tree(CONFIG);
        AndroidMcpPlan.State state=AndroidMcpPlan.inspect(before);
        if(state==AndroidMcpPlan.State.CONFLICT)return "conflict";
        PackageInfo current=installed(c);
        if(current!=null && !trusted(current))return "signer";
        if(current==null || current.getLongVersionCode()<CODE){
            // A running legacy HTTP service is not restarted or updated implicitly.
            if(state==AndroidMcpPlan.State.HTTP && current!=null)return "legacy_update";
            byte[] apk;
            ByteArrayOutputStream buffer=new ByteArrayOutputStream(SIZE);
            Updates.fetch(URL,SIZE,buffer);
            apk=buffer.toByteArray();
            if(apk.length!=SIZE || !SHA.equals(sha(apk)))return "integrity";
            // The pinned hash identifies the exact signed release; stream into pm
            // without writing APKs to a world-accessible location.
            ModuleControl.Raw install=ModuleControl.raw(ModuleControl.CHECK+
                    "exec /system/bin/pm install -r --user 0 -S "+SIZE,apk,8192);
            if(!install.ok())return "install";
            current=installed(c);
            if(!trusted(current) || current.getLongVersionCode()<CODE)return "install";
        }
        if(state==AndroidMcpPlan.State.HTTP && !AndroidMcpPlan.managed(CONFIG))return "existing_http";
        // A separately authorized local Root process runs as Android shell.
        // Do not attempt to elevate a normal, deliberately restricted stdio resource.
        String service=AndroidMcpService.ensure();
        if(!"ready".equals(service))return service;
        if(state==AndroidMcpPlan.State.HTTP)return "managed_ready";
        return AndroidMcpPlan.configure(before,CONFIG);
    }
}
