package app.ssmcp.publisher;

import android.app.*;
import android.content.Intent;
import android.content.pm.*;
import android.os.*;
import java.lang.Process;
import app.ssmcp.relay.PublisherConfig;
import java.io.*;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.concurrent.*;
import org.json.JSONObject;

/** Companion with its own UID. Only structured v1 events return to the manager. */
public final class Publisher extends Service {
    private static final String MANAGER="app.ssmcp.relay",CHANNEL="publishing";
    private static final int CHECK_CLI=25;
    private static final String CLI_VERSION="0.30.12";
    // Publishing blocks its executor until the relay disconnects.
    private final ExecutorService checks=Executors.newSingleThreadExecutor();
    private final Handler main=new Handler(Looper.getMainLooper());
    private final ExecutorService executor=Executors.newSingleThreadExecutor();
    private final String session=UUID.randomUUID().toString();
    private final Messenger binder=new Messenger(new Handler(Looper.getMainLooper(),this::query));
    private final Bundle state=new Bundle();
    private Process core;
    private int generation;
    private boolean active,english;
    private String target,document,scope,peer,fingerprint,loginFlag;
    private long expires;

    @Override public IBinder onBind(Intent i){return binder.getBinder();}
    private boolean query(Message m) {
        if(m.replyTo==null)return true;
        try {
            PackageManager pm=getPackageManager();
            if(pm.getPackageUid(MANAGER,0)!=m.sendingUid)return true;
            int flags=PackageManager.GET_SIGNING_CERTIFICATES;
            Signature[] other=pm.getPackageInfo(MANAGER,flags).signingInfo.getApkContentsSigners();
            Signature[] own=pm.getPackageInfo(getPackageName(),flags).signingInfo.getApkContentsSigners();
            if(other.length!=1 || !Arrays.equals(other,own))return true;
            if(m.what==CHECK_CLI){
                Messenger recipient=m.replyTo;
                checks.execute(()->{
                    Bundle result=new Bundle();
                    result.putString("cliVersion",checkCli());
                    Message reply=Message.obtain(null,CHECK_CLI);
                    reply.setData(result);
                    try{recipient.send(reply);}catch(RemoteException ignored){}
                });
                return true;
            }
            Message reply=Message.obtain();
            Bundle data=new Bundle(state);
            data.putString("session",session);
            data.putBoolean("loginModes",true);
            data.putBoolean("active",active);
            data.putString("target",target);
            data.putString("scope",scope);
            reply.setData(data);
            m.replyTo.send(reply);
        } catch(Exception ignored){}
        return true;
    }
    private String executable(){
        return new File(getApplicationInfo().nativeLibraryDir,"libssmcp.so").getAbsolutePath();
    }
    private String checkCli(){
        // Never pass IPC arguments or relay configuration to the probe.
        Process probe=null;
        try {
            probe=new ProcessBuilder(executable(),"--version").redirectErrorStream(true).start();
            probe.getOutputStream().close();
            try(InputStream in=probe.getInputStream()){
                if(!probe.waitFor(3,TimeUnit.SECONDS) || probe.exitValue()!=0)return "";
                byte[] expected=("ssmcp "+CLI_VERSION+"\n").getBytes(StandardCharsets.US_ASCII);
                for(byte b:expected)if(in.read()!=b)return "";
                return in.read()==-1 ? CLI_VERSION : "";
            }
        }catch(InterruptedException e){
            Thread.currentThread().interrupt();
            return "";
        }catch(IOException | RuntimeException e){return "";}
        finally{if(probe!=null && probe.isAlive())probe.destroyForcibly();}
    }
    @Override public int onStartCommand(Intent i,int flags,int id){
        String action=i==null?"":i.getAction();
        if("STOP".equals(action)) {finish("idle");return START_NOT_STICKY;}
        if(i==null || !session.equals(i.getStringExtra("session"))){
            if(!active)stopSelf();
            return START_NOT_STICKY;
        }
        if("START".equals(action) && !active) {
            english=i.getBooleanExtra("english",false);
            try {
                String user=i.getStringExtra("user"),host=i.getStringExtra("host");
                target=PublisherConfig.target(user,host);
                loginFlag=PublisherConfig.loginFlag(i.getStringExtra("login_mode"));
                scope=UUID.fromString(i.getStringExtra("scope")).toString();
                document=PublisherConfig.parse(i.getStringExtra("config")).runtime(user,host,i.getIntExtra("port",443));
                active=true;
                state.clear();
                state.putString("phase","connecting");
                notice();
                launch(null,null);
            } catch(RuntimeException e) {finish("error");}
        } else if("TRUST".equals(action) && active && "trust".equals(state.getString("phase"))
                && state.getString("nonce").equals(i.getStringExtra("nonce"))
                && SystemClock.elapsedRealtime()<expires) {
            state.clear();
            state.putString("phase","connecting");
            launch(peer,fingerprint);
        }
        return START_NOT_STICKY;
    }
    private void notice(){
        NotificationManager nm=getSystemService(NotificationManager.class);
        nm.createNotificationChannel(new NotificationChannel(CHANNEL,"SSMCP",NotificationManager.IMPORTANCE_LOW));
        PendingIntent stop=PendingIntent.getService(this,1,new Intent(this,Publisher.class).setAction("STOP"),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification.Builder n=new Notification.Builder(this,CHANNEL)
                .setSmallIcon(R.drawable.mark).setContentTitle(english?"Sharing with SSMCP":"SSMCP 正在共享")
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setContentText(target).setOngoing(true).setOnlyAlertOnce(true)
                .addAction(new Notification.Action.Builder(null,english?"Stop":"停止",stop).build());
        Intent open=getPackageManager().getLaunchIntentForPackage(MANAGER);
        if(open!=null)n.setContentIntent(PendingIntent.getActivity(this,0,open,PendingIntent.FLAG_IMMUTABLE));
        startForeground(1,n.build());
    }
    private void finish(String phase) {
        synchronized(this){
            generation++;
            if(core!=null){core.destroy();core=null;}
        }
        active=false;document=null;peer=null;fingerprint=null;
        state.clear();
        state.putString("phase",phase);
        main.removeCallbacksAndMessages(null);
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }
    @Override public void onDestroy(){
        synchronized(this){
            generation++;
            if(core!=null){core.destroy();core=null;}
        }
        main.removeCallbacksAndMessages(null);
        checks.shutdownNow();
        executor.shutdownNow();
        super.onDestroy();
    }
    private synchronized Process start(int ticket,File home,String... args)throws Exception {
        if(ticket!=generation)throw new InterruptedException();
        List<String> cmd=new ArrayList<>();
        cmd.add(executable());
        Collections.addAll(cmd,args);
        ProcessBuilder pb=new ProcessBuilder(cmd).directory(home).redirectErrorStream(true);
        pb.environment().put("HOME",home.getAbsolutePath());
        pb.environment().put("XDG_STATE_HOME",new File(home,"state").getAbsolutePath());
        pb.environment().put("XDG_CONFIG_HOME",new File(home,"config").getAbsolutePath());
        pb.environment().put("SSMCP_DESKTOP_EVENTS","1");
        core=pb.start();
        return core;
    }
    private void launch(String authority,String pin) {
        final int ticket=++generation;
        String config=document,destination=target,flag=loginFlag;
        File home=new File(getNoBackupFilesDir(),scope);
        executor.execute(()->{
            try {
                for(String d:new String[]{"shared","notes","inbox","state","config"}) {
                    File dir=new File(home,d);
                    if(!dir.isDirectory() && !dir.mkdirs())throw new IOException();
                }
                if(authority!=null){
                    Process trust=start(ticket,home,"trust","add",authority,pin);
                    trust.getOutputStream().close();
                    if(!trust.waitFor(10,TimeUnit.SECONDS) || trust.exitValue()!=0)throw new IOException();
                    trust.getInputStream().close();
                }
                Process p=start(ticket,home,"-F","-",flag,destination);
                try(OutputStream out=p.getOutputStream()){out.write(config.getBytes(StandardCharsets.UTF_8));}
                try(BufferedReader in=new BufferedReader(new InputStreamReader(p.getInputStream(),StandardCharsets.UTF_8))){
                    String line;
                    String prefix="ssmcp-event-v1 ";
                    while((line=in.readLine())!=null){
                        if(!line.startsWith(prefix) || line.length()>8192)continue;
                        JSONObject event=new JSONObject(line.substring(prefix.length()));
                        main.post(()->{if(generation==ticket)event(event);});
                    }
                }
                p.waitFor();
                main.post(()->{
                    if(ticket==generation && !"trust".equals(state.getString("phase")))finish("error");
                });
            }catch(Exception e){main.post(()->{if(ticket==generation)finish("error");});}
        });
    }
    private void event(JSONObject e) {
        switch(e.optString("type")){
            case "trust":
                String host=e.optString("authority"),key=e.optString("fingerprint");
                if(!host.matches("([A-Za-z0-9._-]+|\\[[a-fA-F0-9:]+\\]):[0-9]{1,5}") ||
                        !key.matches("SHA256:[A-Za-z0-9+/]{43}")){finish("error");return;}
                peer=host;fingerprint=key;
                state.clear();
                state.putString("phase","trust");
                state.putString("authority",host);
                state.putString("fingerprint",key);
                state.putString("nonce",UUID.randomUUID().toString());
                expires=SystemClock.elapsedRealtime()+300000;
                int ticket=generation;
                main.postDelayed(()->{if(generation==ticket)finish("expired");},300000);
                break;
            case "device_code":
            case "mobile_confirmation":
            case "browser_authorization":
                String kind=e.optString("type"),code=e.optString("code");
                boolean browser="browser_authorization".equals(kind),mobile="mobile_confirmation".equals(kind);
                if((browser && !"--browser".equals(loginFlag))||
                        (mobile && !"--mobile".equals(loginFlag))||
                        (!browser&&!mobile&&!"--device-code".equals(loginFlag))){finish("error");return;}
                try {
                    URI link=URI.create(e.optString("url"));
                    if(!"https".equals(link.getScheme()) || link.getRawUserInfo()!=null ||
                            link.getHost()==null || link.getRawFragment()!=null ||
                            (!browser&&!code.matches("[A-Za-z0-9-]{1,64}")))throw new IllegalArgumentException();
                    state.clear();
                    state.putString("phase",browser?"oauth":mobile?"mobile":"code");
                    state.putString("url",link.toASCIIString());
                    if(!browser)state.putString("code",code);
                }catch(Exception bad){finish("error");}
                break;
            case "publisher":
                state.clear();
                state.putString("phase","connected".equals(e.optString("state"))?"online":"connecting");
                break;
        }
    }
}
