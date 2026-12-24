package app.ssmcp.relay;

import android.app.Dialog;
import android.content.*;
import android.content.pm.*;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.*;
import android.text.*;
import android.view.*;
import android.widget.*;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.function.Consumer;

/** Single configuration for every relay. Pairings stay separate for each login. */
final class ServiceSheet implements ServiceConnection {
    private final Main a;
    private final Relay relay;
    private final SharedPreferences prefs;
    private final String epoch,scope;
    private final URI origin;
    private final Dialog sheet;
    private final LinearLayout buttons;
    private final TextView status;
    private final Handler main=new Handler(Looper.getMainLooper());
    private final Messenger inbox=new Messenger(new Handler(Looper.getMainLooper(),this::receive));
    private Messenger service;
    private Bundle last;
    private boolean bound,updateAvailable;
    private String previous="",account="",verifiedAccount="";
    private final Runnable poll=this::check;
    private String t(String zh,String en){return a.lang(zh,en);}
    private String config(){return prefs.getString("config",PublisherConfig.template(PublisherConfig.HOSTNAME));}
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
        a.row(page,"shield",t("本机 Root 服务与 Android MCP","Local root service and Android MCP"),
                t("进程 · 配置 · 安装","Process · Configuration · Install"),a.sub,()->new LocalModuleSheet(a));
        if(!Setup.rootMode(a))a.row(page,"doc",t("插件管理 · Root 模式","Plugins · Root mode"),
                t("普通模式不执行第三方插件","Standard mode does not run third-party plugins"),a.sub,()->new PluginSheet(a));
        a.row(page,"settings",t("切换运行方式","Change setup"),null,a.sub,this::sheetDismissForSetup);
        sheet=a.sheet(page);
        sheet.setOnDismissListener(d->{main.removeCallbacksAndMessages(null);detach();});
        attach();
    }
    private void sheetDismissForSetup(){sheet.dismiss();Setup.choose(a);}
    private void detach(){
        if(bound){a.unbindService(this);bound=false;}
        service=null;
    }
    private void attach(){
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
            if(!ServiceApk.supported()){
                status.setText(t("服务扩展需要 ARM64 或 x86-64 设备","The extension requires ARM64 or x86-64"));return;
            }
            status.setText(t("未安装普通模式扩展","Standard extension not installed"));
            a.space(buttons,8);
        }catch(SecurityException e){offline();}
    }
    private void offline(){status.setText(t("暂时无法连接扩展，请刷新","Cannot connect. Tap refresh to retry."));}
    private void hint(LinearLayout v,String s){a.text(v,s,14,a.sub,false);a.space(v,8);}
    private void action(LinearLayout v,String s,boolean primary,Runnable r){
        a.space(v,10);a.add(v,a.button(s,primary,r));
    }
    private void install(){
        if(last!=null && last.getBoolean("active"))return;
        sheetDismissForSetup();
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
            if(updateAvailable) action(buttons,t("更新 CLI 扩展","Update CLI extension"),false,this::install);
            return true;
        }
        String label="online".equals(phase)?t("已连接","Connected"):
                "trust".equals(phase)?t("核对服务器身份","Verify server identity"):
                "code".equals(phase)?t("等待设备授权","Waiting for approval"):
                "mobile".equals(phase)?t("等待手机审批","Waiting for mobile approval"):
                "oauth".equals(phase)?t("等待浏览器授权","Waiting for browser authorization"):t("连接中","Connecting");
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
        }else if("code".equals(phase)||"mobile".equals(phase)||"oauth".equals(phase)){
            if(!"oauth".equals(phase))a.text(buttons,b.getString("code"),24,a.ink,true).setTextIsSelectable(true);
            if("mobile".equals(phase))hint(buttons,t("请在此前已授权的 App 中打开审批；通知取决于系统权限和轮询。","Open approvals in an already authorized app. Notifications depend on permission and polling."));
            if("oauth".equals(phase))hint(buttons,t("请在此设备浏览器中完成 OAuth 并返回。","Complete OAuth in a browser on this device and return."));
            Uri link=Uri.parse(b.getString("url"));
            hint(buttons,link.getHost());
            action(buttons,"oauth".equals(phase)?t("打开浏览器 OAuth","Open browser OAuth"):t("打开设备授权页","Open device approval"),true,()->{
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
        if(last==null||!last.getBoolean("loginModes")){
            a.note(t("请先更新 CLI 扩展以使用新的登录方式。","Update the CLI extension before using the new sign-in methods."));
            return;
        }
        verifiedAccount="";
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
        a.section(page,t("登录方式","Sign-in method"));
        TextView discovery=a.text(page,"",13,a.sub,false);
        String[] modes={"device-code","mobile","oauth"};
        String[] labels={t("设备码","Device code"),t("手机 App 审批","Mobile app approval"),t("浏览器 OAuth","Browser OAuth")};
        TextView[] choices=new TextView[3];
        int[] ticket={0};
        PublisherLoginOptions[] latest={null};
        String[] checked={""};
        for(int j=0;j<modes.length;j++){
            final int idx=j;
            choices[j]=a.add(page,a.button(labels[j],j==0,()->{
                String user=name.getText().toString().trim();
                PublisherLoginOptions found=latest[0];
                if(!d.isShowing()||!relay.current(epoch)||!user.equals(checked[0])||found==null||
                        (idx==0&&!found.deviceCode)||(idx==1&&(!found.mobile||!user.equals(verifiedAccount)))||
                        (idx==2&&!found.oauth))return;
                account=user;d.dismiss();
                send("START",i->i.putExtra("user",user).putExtra("host",origin.getHost()).putExtra("port",origin.getPort()<0?443:origin.getPort())
                        .putExtra("scope",scope).putExtra("config",cfg.document).putExtra("english",t("中","en").equals("en"))
                        .putExtra("login_mode",modes[idx]));
            }));
            choices[j].setEnabled(false);
        }
        Runnable check=()->{
            if(!d.isShowing())return;
            int requested=++ticket[0];latest[0]=null;
            for(TextView v:choices)v.setEnabled(false);
            String user=name.getText().toString().trim();
            try{PublisherConfig.target(user,origin.getHost());}
            catch(IllegalArgumentException invalid){discovery.setText(t("请填写有效的连接名","Enter a valid connection name"));return;}
            discovery.setText(t("正在核对中继支持的登录方式…","Checking advertised sign-in methods…"));
            new Thread(()->{
                PublisherLoginOptions result=null;
                try{result=PublisherLoginOptions.discover(origin,user);}catch(Exception ignored){}
                PublisherLoginOptions found=result;
                a.runOnUiThread(()->{
                    if(!d.isShowing()||!relay.current(epoch)||requested!=ticket[0])return;
                    latest[0]=found;checked[0]=user;
                    if(found==null){discovery.setText(t("未能验证中继的登录能力，请核对 HTTPS 地址后重试。","Could not verify sign-in methods. Check the relay HTTPS address and retry."));return;}
                    choices[0].setEnabled(found.deviceCode);
                    choices[1].setEnabled(found.mobile&&user.equals(verifiedAccount));
                    choices[2].setEnabled(found.oauth);
                    discovery.setText(t("手机审批需要该已授权账号绑定的发布连接名。","Mobile approval requires the linked publishing name of this authorized account."));
                });
            },"Publisher-discovery").start();
        };
        name.addTextChangedListener(new TextWatcher(){
            public void beforeTextChanged(CharSequence s,int st,int c,int a){}
            public void onTextChanged(CharSequence s,int st,int before,int c){
                latest[0]=null;++ticket[0];for(TextView v:choices)v.setEnabled(false);
                main.removeCallbacks(check);main.postDelayed(check,350);
            }
            public void afterTextChanged(Editable e){}
        });
        a.add(page,a.button(t("重新核对登录方式","Check sign-in methods again"),false,check));
        check.run();
        new Thread(()->{
            try{
                String user=relay.inbox().optString("account","");
                PublisherConfig.target(user,origin.getHost());
                a.runOnUiThread(()->{
                    if(d.isShowing() && relay.current(epoch)){
                        verifiedAccount=user;
                        if(name.length()==0){account=user;name.setText(user);}else check.run();
                    }
                });
            }catch(Exception ignored){}
        },"Publisher-account").start();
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
        hint(p,t("全局一份。${HOSTNAME} 自动解析本机名称；已有自定义名称可保留。挂载目标从本设备根目录开始，例如 /files；只读 FHS 视图中是 /mnt/<设备名>/files。配置无需填写设备名。源目录仅限 shared、inbox 和 notes。更改在下次启动时生效。",
                "Shared across relays. ${HOSTNAME} resolves the local device name; keep any existing custom name. Mount targets start at this device’s root, e.g. /files; in read-only FHS it appears at /mnt/<device>/files. Keep the device name out of the key. Sources are limited to shared, inbox and notes. Changes apply on next start."));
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
                chip(chips,"publisher_name",()->replace(editor,from,to,"publisher_name = \"${HOSTNAME}\""));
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
                t("保存后全局生效。","Applies to all relays when saved."),t("载入","Load"),()->editor.setText(PublisherConfig.template(PublisherConfig.HOSTNAME))));
    }
    private void chip(LinearLayout row,String label,Runnable run){
        TextView v=a.put(row,a.type(label,14,a.blue,true),a.wrap,a.dp(46),0);
        v.setGravity(Gravity.CENTER);a.pad(v,12,0);a.hit(v,0,12,run);
    }
    private static void replace(EditText editor,int start,int end,String text){
        editor.getText().replace(start,end,text);
        editor.setSelection(Math.min(editor.length(),start+text.length()));
    }

}
