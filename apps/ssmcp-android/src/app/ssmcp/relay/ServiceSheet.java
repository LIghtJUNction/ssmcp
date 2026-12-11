package app.ssmcp.relay;

import android.app.Dialog;
import android.content.*;
import android.content.pm.*;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.*;
import android.provider.Settings;
import android.text.*;
import android.view.*;
import android.widget.*;
import java.io.*;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;
import org.json.JSONObject;

/** Single configuration for every relay. Pairings stay separate for each login. */
final class ServiceSheet implements ServiceConnection {
    private final Main a;
    private final Relay relay;
    private final SharedPreferences prefs;
    private final String epoch,scope;
    private final URI origin;
    private final Dialog sheet;
    private final LinearLayout buttons,module;
    private final TextView status,moduleState;
    private final Handler main=new Handler(Looper.getMainLooper());
    private final Messenger inbox=new Messenger(new Handler(Looper.getMainLooper(),this::receive));
    private Messenger service;
    private Bundle last;
    private boolean bound,downloading,rootBusy,updateAvailable;
    private String previous="",account="";
    private final Runnable poll=this::check;
    private String t(String zh,String en){return a.lang(zh,en);}
    private String config(){return prefs.getString("config",PublisherConfig.template("my-phone"));}
    private Intent intent(){return new Intent().setClassName(ServiceApk.PACKAGE,ServiceApk.PACKAGE+".Publisher");}
    ServiceSheet(Main host,Relay current) {
        a=host;relay=current;origin=URI.create(relay.origin);epoch=relay.cacheEpoch();
        scope=UUID.nameUUIDFromBytes((relay.id+"/"+epoch).getBytes(StandardCharsets.UTF_8)).toString();
        prefs=a.getSharedPreferences("publisher",0);
        LinearLayout page=a.line(true),heading=a.add(page,a.line(false));
        a.put(heading,a.type(t("本机服务","Local service"),26,a.ink,true),0,a.wrap,1);
        a.put(heading,a.icon("refresh",a.blue,t("刷新","Refresh"),this::attach),a.dp(48),a.dp(48),0);
        a.trim(a.text(page,relay.origin,14,a.sub,false));
        a.space(page,18);
        status=a.text(page,"",15,a.ink,true);
        buttons=a.add(page,a.line(true));
        a.row(page,"doc",t("共享配置","Shared configuration"),t("所有中继共用 · config.toml","One config.toml for all relays"),a.sub,this::edit);
        a.section(page,t("已有模块","Installed module"));
        moduleState=a.text(page,t("仅在你点按并确认后请求 Root。","Root access is requested only after confirmation."),14,a.sub,false);
        module=a.add(page,a.line(true));
        a.row(module,"shield",t("连接 Magisk 或 KernelSU","Connect Magisk or KernelSU"),null,a.blue,()->control("status"));
        sheet=a.sheet(page);
        sheet.setOnDismissListener(d->{main.removeCallbacksAndMessages(null);detach();});
        attach();
    }
    private void detach(){
        if(bound){a.unbindService(this);bound=false;}
        service=null;
    }
    private void attach(){
        if(downloading)return;
        detach();main.removeCallbacks(poll);previous="";last=null;
        buttons.removeAllViews();
        PackageManager pm=a.getPackageManager();
        try {
            PackageInfo installed=pm.getPackageInfo(ServiceApk.PACKAGE,PackageManager.GET_SIGNING_CERTIFICATES);
            if(!ServiceApk.trusted(a,installed)) {
                status.setText(t("服务签名不一致，已阻止连接","Service signature mismatch. Connection blocked."));return;
            }
            updateAvailable=installed.getLongVersionCode()<ServiceApk.VERSION_CODE;
            status.setText(t("正在连接服务","Connecting to service"));
            bound=a.bindService(intent(),this,Context.BIND_AUTO_CREATE);
            if(!bound)offline();
        }catch(PackageManager.NameNotFoundException e){
            if(!Arrays.asList(Build.SUPPORTED_ABIS).contains("arm64-v8a")){
                status.setText(t("服务扩展需要 ARM64 设备","The extension requires ARM64"));return;
            }
            status.setText(t("可选扩展 · 独立运行，无需 Root","Optional extension · no root required"));
            a.space(buttons,8);
            hint(buttons,t("仅在你启动共享时显示服务通知。安装后回到这里点刷新。","Only active sharing uses a service notification. Refresh after installation."));
            action(buttons,t("下载并安装服务","Download and install"),true,this::install);
        }catch(SecurityException e){offline();}
    }
    private void offline(){status.setText(t("暂时无法连接扩展，请刷新","Cannot connect. Tap refresh to retry."));}
    private void hint(LinearLayout v,String s){a.text(v,s,14,a.sub,false);a.space(v,8);}
    private void action(LinearLayout v,String s,boolean primary,Runnable r){
        a.space(v,10);a.add(v,a.button(s,primary,r));
    }
    private void install(){
        if(downloading)return;
        if(!a.getPackageManager().canRequestPackageInstalls()){
            try{a.startActivity(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,Uri.parse("package:"+a.getPackageName())));}
            catch(Exception e){a.note(t("请允许安装应用","Allow app installation"));}
            return;
        }
        if(last!=null && last.getBoolean("active"))return;
        downloading=true;
        buttons.removeAllViews();
        detach();
        main.removeCallbacks(poll);
        status.setText(t("正在下载并核对签名","Downloading and checking signature"));
        new Thread(()->{
            boolean ready=false;
            try{ServiceApk.download(a.getApplicationContext());ready=true;}catch(Exception ignored){}
            boolean valid=ready;
            a.runOnUiThread(()->{
                downloading=false;
                if(!sheet.isShowing() || a.isDestroyed())return;
                if(!valid){
                    status.setText(t("下载或签名校验失败","Download or signature check failed."));
                    action(buttons,t("重试","Retry"),true,this::install);
                    return;
                }
                status.setText(t("安装后点右上角刷新","Refresh after installing"));
                try{a.startActivity(new Intent(Intent.ACTION_VIEW).setDataAndType(ServiceApk.uri(a),ServiceApk.TYPE)
                        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION));}
                catch(Exception e){status.setText(t("找不到系统安装器","No package installer available"));}
            });
        },"Publisher-download").start();
    }
    @Override public void onServiceConnected(ComponentName c,IBinder b){
        service=new Messenger(b);check();
    }
    @Override public void onServiceDisconnected(ComponentName c){service=null;offline();}
    @Override public void onBindingDied(ComponentName c){detach();offline();}
    @Override public void onNullBinding(ComponentName c){detach();offline();}
    private void check(){
        main.removeCallbacks(poll);
        if(service==null || !sheet.isShowing() || a.isDestroyed())return;
        if(sheet.getWindow().getDecorView().hasWindowFocus() || last==null){
            try{Message m=Message.obtain();m.replyTo=inbox;service.send(m);}
            catch(RemoteException e){offline();return;}
        }
        if(last==null || last.getBoolean("active"))main.postDelayed(poll,1700);
    }
    private boolean receive(Message m){
        if(!sheet.isShowing() || service==null)return true;
        try{if(a.getPackageManager().getPackageUid(ServiceApk.PACKAGE,0)!=m.sendingUid)return true;}
        catch(Exception e){return true;}
        Bundle b=m.getData();last=b;
        boolean active=b.getBoolean("active");
        String phase=b.getString("phase","idle"),target=b.getString("target","");
        String token=b.getString("session")+phase+target+b.getString("nonce","")+b.getString("code","");
        if(token.equals(previous))return true;
        previous=token;buttons.removeAllViews();
        if(!active){
            status.setText("error".equals(phase)?t("连接失败，请核对连接名和网络","Check the connection name and network"):
                    "expired".equals(phase)?t("本次确认已过期","Confirmation expired"):t("已停止","Stopped"));
            action(buttons,t("连接当前中继","Connect to this relay"),true,this::pair);
            if(updateAvailable) action(buttons,t("更新服务扩展","Update extension"),false,this::install);
            return true;
        }
        String label="online".equals(phase)?t("已连接","Connected"):
                "trust".equals(phase)?t("核对服务器身份","Verify server identity"):
                "code".equals(phase)?t("等待设备授权","Waiting for approval"):t("连接中","Connecting");
        status.setText(label+" · "+target);
        a.space(buttons,10);
        if(!scope.equals(b.getString("scope"))){
            hint(buttons,t("正在共享到其他账号。切换前请先停止。","Another login is sharing. Stop it before switching."));
        }else if("trust".equals(phase)){
            hint(buttons,b.getString("authority"));
            a.text(buttons,b.getString("fingerprint"),14,a.ink,true).setTextIsSelectable(true);
            action(buttons,t("核对 TLS 公钥","Verify TLS key"),true,()->confirm(t("信任服务器","Trust server"),
                    b.getString("authority")+"\n"+b.getString("fingerprint")+"\n\n"+
                    t("请向运营者核对以上指纹。","Verify this fingerprint with the operator."),
                    t("已核对并信任","Verified, trust"),()->{
                        if(last!=null && b.getString("nonce").equals(last.getString("nonce")))send("TRUST",i->i.putExtra("nonce",b.getString("nonce")));
                    }));
        }else if("code".equals(phase)){
            a.text(buttons,b.getString("code"),24,a.ink,true).setTextIsSelectable(true);
            Uri link=Uri.parse(b.getString("url"));
            hint(buttons,link.getHost());
            action(buttons,t("打开设备授权","Open device approval"),true,()->{
                if(!relay.current(epoch))return;
                try{a.startActivity(new Intent(Intent.ACTION_VIEW,link));}
                catch(Exception e){a.note(t("找不到浏览器","No browser available"));}
            });
        }
        action(buttons,t("停止共享","Stop sharing"),false,()->send("STOP",i->{}));
        return true;
    }
    private void send(String verb,Consumer<Intent> setup){
        if(last==null || service==null || (!"STOP".equals(verb)&&!relay.current(epoch)))return;
        Intent i=intent().setAction(verb).putExtra("session",last.getString("session"));
        setup.accept(i);
        try{
            if("START".equals(verb))a.startForegroundService(i);else a.startService(i);
            last=null;previous="";main.postDelayed(poll,300);
        }catch(RuntimeException e){offline();}
    }
    private void pair(){
        LinearLayout page=a.line(true);
        a.title(page,t("连接本机","Pair device"));
        a.space(page,10);
        hint(page,t("请使用当前账号的连接名。扩展会单独申请设备授权。","Use this account’s connection name. The extension requests its own grant."));
        EditText name=a.add(page,a.input(t("连接名","Connection name")));
        name.setText(account);
        a.text(page,"@"+origin.getRawAuthority(),15,a.sub,false);
        PublisherConfig cfg=PublisherConfig.parse(config());
        a.section(page,cfg.device+" · "+cfg.count+t(" 个挂载"," mounts"));
        hint(page,t("仅共享扩展内所选目录，服务运行时会显示共享通知。","Only selected extension folders are shared. A notification is posted during sharing."));
        Dialog d=a.sheet(page);
        if(account.isEmpty())new Thread(()->{
            try{
                String user=relay.inbox().optString("account","");
                PublisherConfig.target(user,origin.getHost());
                a.runOnUiThread(()->{
                    if(d.isShowing() && relay.current(epoch) && name.length()==0){account=user;name.setText(user);}
                });
            }catch(Exception ignored){}
        },"Publisher-account").start();
        action(page,t("开始连接","Start connection"),true,()->{
            String user=name.getText().toString().trim();
            try{PublisherConfig.target(user,origin.getHost());}
            catch(IllegalArgumentException e){name.setError(t("请填写有效的连接名","Enter a valid connection name"));return;}
            account=user;d.dismiss();
            send("START",i->i.putExtra("user",user).putExtra("host",origin.getHost()).putExtra("port",origin.getPort()<0?443:origin.getPort())
                    .putExtra("scope",scope).putExtra("config",cfg.document).putExtra("english",t("中","en").equals("en")));
        });
    }
    private void confirm(String title,String text,String label,Runnable run){
        LinearLayout page=a.line(true);a.title(page,title);a.space(page,15);hint(page,text);
        Dialog d=a.sheet(page);
        action(page,label,true,()->{d.dismiss();run.run();});
        action(page,t("取消","Cancel"),false,d::dismiss);
    }
    private void edit(){
        LinearLayout p=a.line(true);
        a.title(p,"config.toml");
        a.space(p,10);
        hint(p,t("全局一份。目录仅限扩展内的 shared、inbox 和 notes。更改在下次启动时生效。",
                "Shared across relays. Only shared, inbox and notes inside the extension are available. Changes apply on next start."));
        EditText editor=a.add(p,new EditText(a));
        editor.setTextColor(a.ink);editor.setTextSize(14);editor.setTypeface(Typeface.MONOSPACE);
        editor.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        editor.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
        editor.setSaveEnabled(false);editor.setMinLines(6);editor.setMaxLines(11);
        editor.setBackground(a.box(a.soft,14));a.pad(editor,12,12);
        editor.setGravity(Gravity.TOP|Gravity.START);
        editor.setFilters(new InputFilter[]{new InputFilter.LengthFilter(16384)});
        editor.setText(config());
        a.space(p,10);
        TextView feedback=a.text(p,"",14,a.sub,false);
        HorizontalScrollView scroll=a.add(p,new HorizontalScrollView(a));
        scroll.setHorizontalScrollBarEnabled(false);
        LinearLayout chips=a.line(false);scroll.addView(chips);
        Runnable complete=()->{
            String value=editor.getText().toString();
            String summary;
            try{
                PublisherConfig cfg=PublisherConfig.parse(value);
                summary=cfg.device+" · "+cfg.count+t(" 个挂载"," mounts");feedback.setTextColor(a.good);
            }catch(IllegalArgumentException bad){
                summary=t("请核对第 "+bad.getMessage()+" 行","Check line "+bad.getMessage());feedback.setTextColor(a.red);
            }
            feedback.setText(summary);chips.removeAllViews();
            int pos=Math.max(0,Math.min(editor.getSelectionStart(),value.length()));
            int from=value.lastIndexOf('\n',pos-1)+1;
            int end=value.indexOf('\n',pos);int to=end<0?value.length():end;
            String prefix=value.substring(from,pos);
            if(!value.contains("publisher_name") || prefix.trim().startsWith("p"))
                chip(chips,"publisher_name",()->replace(editor,from,to,"publisher_name = \"my-phone\""));
            if(!value.contains("[mounts]"))
                chip(chips,"[mounts]",()->replace(editor,from,to,"[mounts]\n"));
            if(prefix.contains("source") || prefix.contains("mode")){
                String key=prefix.contains("mode")?"mode":"source";
                int index=from+prefix.lastIndexOf(key),eq=value.indexOf('=',index);
                int begin=eq<0 || eq>=to?index+key.length():eq+1;
                int stop=begin;
                while(stop<to && ",}".indexOf(value.charAt(stop))<0)stop++;
                final int after=stop;
                for(String choice:key.equals("mode")?new String[]{"0755","0555","0700","0500"}:new String[]{"shared","inbox","notes"}){
                    chip(chips,choice,()->replace(editor,index,after,key+" = \""+choice+"\""));
                }
            }
            for(String folder:new String[]{"shared","inbox","notes"}){
                String name=folder.equals("shared")?"files":folder;
                if(value.contains("\"/"+name+"\""))continue;
                String row=PublisherConfig.entry(name,folder,"0755");
                chip(chips,"+ /"+name,()->replace(editor,value.length(),value.length(),
                        (value.endsWith("\n")?"":"\n")+(value.contains("[mounts]")?"":"[mounts]\n")+row+"\n"));
            }
        };
        editor.addTextChangedListener(new TextWatcher(){
            public void beforeTextChanged(CharSequence s,int i,int n,int after){}
            public void onTextChanged(CharSequence s,int i,int n,int after){}
            public void afterTextChanged(Editable e){complete.run();}
        });
        editor.setOnClickListener(v->complete.run());
        editor.setSelection(editor.length());complete.run();
        Dialog d=a.sheet(p);
        action(p,t("保存配置","Save configuration"),true,()->{
            try{
                String value=editor.getText().toString();
                PublisherConfig.parse(value);
                prefs.edit().putString("config",value).apply();d.dismiss();
                a.note(t("配置已保存","Configuration saved"));
            }catch(IllegalArgumentException e){editor.setError(feedback.getText());}
        });
        action(p,t("载入模板","Load template"),false,()->confirm(t("替换编辑内容","Replace editor text"),
                t("保存后全局生效。","Applies to all relays when saved."),t("载入","Load"),()->editor.setText(PublisherConfig.template("my-phone"))));
    }
    private void chip(LinearLayout row,String label,Runnable run){
        TextView v=a.put(row,a.type(label,14,a.blue,true),a.wrap,a.dp(46),0);
        v.setGravity(Gravity.CENTER);a.pad(v,12,0);a.hit(v,0,12,run);
    }
    private static void replace(EditText editor,int start,int end,String text){
        editor.getText().replace(start,end,text);
        editor.setSelection(Math.min(editor.length(),start+text.length()));
    }

    private void control(String op){
        if(rootBusy)return;
        String label="start".equals(op)?t("启动模块","Start module"):"stop".equals(op)?t("停止模块","Stop module"):
                "restart".equals(op)?t("重启模块","Restart module"):t("查看模块状态","Read module status");
        String warning="status".equals(op)?t("仅请求 Root 读取已安装模块的运行状态。","Request root to read the installed module’s status."):
                t("模块使用自己的配置和 Root 权限。停止或重启会断开该模块的现有连接。","The module uses its own configuration and root permissions. Stopping or restarting disconnects its clients.");
        confirm(label,warning,label,()->{
            if(rootBusy)return;
            rootBusy=true;
            moduleState.setText(t("等待 Root 授权","Waiting for root approval"));
            new Thread(()->{
                String state;
                try{state=moduleStatus(op);}catch(Exception e){state="unavailable";}
                String result=state;
                a.runOnUiThread(()->{
                    rootBusy=false;
                    if(!sheet.isShowing())return;
                    if("unavailable".equals(result)){
                        moduleState.setText(t("未获授权、模块未安装或操作失败","Permission denied, module missing or action failed"));return;
                    }
                    String text;
                    switch(result){
                        case "connected":text=t("在线","Online");break;
                        case "partial":text=t("部分在线","Partially connected");break;
                        case "stopped":text=t("已停止","Stopped");break;
                        case "connecting":text=t("连接中","Connecting");break;
                        default:text=t("需要在模块中检查配置与授权","Check configuration and authorization in the module");
                    }
                    moduleState.setText(text);
                    module.removeAllViews();
                    a.row(module,"refresh",t("刷新状态","Refresh status"),null,a.sub,()->control("status"));
                    if(result.equals("stopped")){
                        a.row(module,"power",t("启动模块","Start module"),null,a.blue,()->control("start"));
                    }else{
                        a.row(module,"refresh",t("重启模块","Restart module"),null,a.blue,()->control("restart"));
                        a.row(module,"power",t("停止模块","Stop module"),null,a.red,()->control("stop"));
                    }
                });
            },"Module-control").start();
        });
    }
    // Every action is fixed. Neither relay data nor editor text reaches su.
    private static String moduleStatus(String op)throws Exception {
        String ctl="/system/bin/sh /data/adb/modules/ssmcp/control.sh ";
        String check=ctl+"status",cmd;
        switch(op){
            case "status":cmd=check;break;
            case "stop":cmd=ctl+"stop >/dev/null && "+check;break;
            case "start":cmd=ctl+"start >/dev/null && sleep 1 && "+check;break;
            case "restart":cmd=ctl+"stop >/dev/null && "+ctl+"start >/dev/null && sleep 1 && "+check;break;
            default:throw new IllegalArgumentException();
        }
        java.lang.Process p=new ProcessBuilder("su","-c",cmd).redirectError(new File("/dev/null")).start();
        try{
            p.getOutputStream().close();
            if(!p.waitFor(40,TimeUnit.SECONDS) || p.exitValue()!=0)throw new IOException();
            try(InputStream in=p.getInputStream()){
                ByteArrayOutputStream buf=new ByteArrayOutputStream();byte[] block=new byte[1024];
                for(int n;(n=in.read(block))>0;){
                    if(buf.size()+n>32768)throw new IOException();
                    buf.write(block,0,n);
                }
                return new JSONObject(buf.toString("UTF-8")).getString("state");
            }
        }finally{p.destroy();}
    }
}
