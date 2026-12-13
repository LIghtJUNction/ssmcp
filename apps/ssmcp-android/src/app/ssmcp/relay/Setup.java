package app.ssmcp.relay;

import android.content.*;
import android.content.pm.*;
import android.net.Uri;
import android.os.*;
import android.provider.Settings;
import android.view.*;
import android.widget.*;

/** No relay is opened until an installed backend answers a local check. */
final class Setup {
    private static final String FILE="local-runtime", KEY="mode", CLI="cli", ROOT="root";
    private static final int SOURCES=6120, INSTALL=6121, CHECK_CLI=25;
    private final Main a;
    private final TextView cli,root,status;
    private final Runnable enter;
    private final Handler handler=new Handler(Looper.getMainLooper());
    private final SharedPreferences prefs;
    private String pending;
    private boolean busy,closed;
    private int returned;
    private Probe probe;

    static void choose(Main host){
        host.getSharedPreferences(FILE,0).edit().remove(KEY).apply();
        host.recreate();
    }
    static boolean rootMode(Context c){
        return ROOT.equals(c.getSharedPreferences(FILE,0).getString(KEY,""));
    }
    static boolean configured(Context c){
        String mode=c.getSharedPreferences(FILE,0).getString(KEY,"");
        return CLI.equals(mode) || ROOT.equals(mode);
    }
    private String t(String zh,String en){return a.lang(zh,en);}

    Setup(Main host,LinearLayout page,Runnable enter){
        a=host;this.enter=enter;
        prefs=a.getSharedPreferences(FILE,0);
        pending=prefs.getString(KEY,"");
        a.fill(page);
        LinearLayout brand=a.add(page,a.line(false));
        a.put(brand,a.new Mark(false),a.dp(36),a.dp(36),0);
        a.space(brand,12);
        a.put(brand,a.type("SSMCP",18,a.ink,true),a.wrap,a.wrap,0);
        a.fill(brand);
        a.put(brand,a.icon("palette",a.sub,t("主题","Theme"),()->{
            if(!busy)new ThemeSheet(a);
        }),a.dp(48),a.dp(48),0);
        a.space(page,28);
        a.title(page,t("选择运行方式","Choose a setup"));
        a.space(page,12);
        a.text(page,t("完成一种方式后即可进入 SSMCP。","Complete one option to open SSMCP."),16,a.sub,false);
        a.section(page,t("普通模式","Standard"));
        a.text(page,t("安装包含 CLI 的独立服务扩展，无需 Root。","Install the companion service with the CLI. No root needed."),15,a.ink,false);
        a.space(page,14);
        cli=a.add(page,a.button("",true,()->checkCli(true)));
        updateButton();
        a.section(page,t("Root 模式","Root"));
        a.text(page,t("先在 Magisk 或 KernelSU 中刷入 SSMCP 模块并重启。授权后，应用会在启动时检查模块。",
                "Install the SSMCP module in Magisk or KernelSU and reboot. After approval, the app checks the module on startup."),15,a.ink,false);
        a.space(page,14);
        root=a.add(page,a.button(t("授权 Root 并识别模块","Grant root and check module"),false,this::checkRoot));
        TextView get=a.add(page,a.type(t("下载 Magisk 模块","Download Magisk module"),14,a.blue,true));
        get.setGravity(Gravity.CENTER);get.setMinHeight(a.dp(48));
        a.hit(get,0,20,()->{
            if(busy)return;
            try{a.startActivity(new Intent(Intent.ACTION_VIEW,Uri.parse(UpdatePolicy.ROOT+"latest/download/ssmcp-magisk-arm64.zip")));}
            catch(ActivityNotFoundException e){fail(t("未找到浏览器","No browser available"));}
        });
        status=a.text(page,"",14,a.red,false);
        status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        a.fill(page);
    }
    private PackageInfo companion(){
        try{return a.getPackageManager().getPackageInfo(ServiceApk.PACKAGE,PackageManager.GET_SIGNING_CERTIFICATES);}
        catch(PackageManager.NameNotFoundException e){return null;}
    }
    private void updateButton(){
        PackageInfo info=companion();
        cli.setText(info==null?t("安装 SSMCP CLI","Install SSMCP CLI"):
                info.getLongVersionCode()<ServiceApk.VERSION_CODE?t("更新 SSMCP CLI","Update SSMCP CLI"):
                t("使用已安装的 CLI","Use installed CLI"));
    }
    void resume(){
        if(closed || a.gate.blocked())return;
        updateButton();
        int result=returned;returned=0;
        String selected=pending;pending="";
        if(result==SOURCES){
            if(a.getPackageManager().canRequestPackageInstalls())checkCli(true);
            else fail(t("未允许安装扩展，可重新授权或选择 Root 模式。","Installation permission is off. Retry or choose root."));
        }else if(result==INSTALL){
            ServiceApk.clear(a);
            checkCli(false);
        }else if(ROOT.equals(selected))checkRoot();
        else if(CLI.equals(selected))checkCli(false);
    }
    void result(int request){
        if(request==SOURCES || request==INSTALL)returned=request;
    }
    private void working(boolean active,String message){
        busy=active;
        root.setEnabled(!busy);cli.setEnabled(!busy);
        root.setAlpha(active?.55f:1f);cli.setAlpha(active?.55f:1f);
        status.setTextColor(active?a.sub:a.red);
        status.setText(message);
    }
    private void fail(String message){
        if(closed)return;
        prefs.edit().remove(KEY).apply();
        working(false,message);
        updateButton();
    }
    private void success(String mode){
        if(closed || a.isFinishing() || a.isDestroyed())return;
        prefs.edit().putString(KEY,mode).apply();
        close();
        enter.run();
    }
    void close(){
        closed=true;
        if(probe!=null)probe.detach();
        handler.removeCallbacksAndMessages(null);
    }
    private void checkRoot(){
        if(closed || busy)return;
        working(true,t("等待 Root 授权并检查模块…","Waiting for root and checking the module…"));
        new Thread(()->{
            ModuleControl.Result result=ModuleControl.run("status");
            a.runOnUiThread(()->{
                if(closed)return;
                if(result.ready())success(ROOT);else fail(result.label(a));
            });
        },"SSMCP-module-check").start();
    }
    private void checkCli(boolean install){
        if(closed || busy)return;
        PackageInfo info=companion();
        if(info!=null && !ServiceApk.trusted(a,info)){
            fail(t("扩展签名不匹配，已停止连接。","The extension signature does not match."));return;
        }
        if(info!=null && info.applicationInfo!=null && !info.applicationInfo.enabled){
            fail(t("请在系统设置中启用 SSMCP Publisher。","Enable SSMCP Publisher in Android settings."));return;
        }
        if(info==null || info.getLongVersionCode()<ServiceApk.VERSION_CODE){
            if(!install){fail(t("未完成安装，请安装或更新 CLI。","Install or update the CLI to continue."));return;}
            if(!ServiceApk.supported()){
                fail(t("扩展需要 ARM64 或 x86-64 设备。","The extension requires ARM64 or x86-64."));return;
            }
            install();return;
        }
        working(true,t("正在验证 CLI…","Checking the CLI…"));
        probe=new Probe();probe.start();
    }
    private void install(){
        if(!a.getPackageManager().canRequestPackageInstalls()){
            try{a.startActivityForResult(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.parse("package:"+a.getPackageName())),SOURCES);}
            catch(RuntimeException e){fail(t("无法打开安装权限设置。","Cannot open installation settings."));}
            return;
        }
        working(true,t("正在核对扩展签名…","Verifying the extension signature…"));
        new Thread(()->{
            try{ServiceApk.prepare(a.getApplicationContext());}
            catch(Exception e){a.runOnUiThread(()->fail(t("扩展校验失败，请重新安装 SSMCP。","Extension verification failed. Reinstall SSMCP.")));return;}
            a.runOnUiThread(()->{
                if(closed || a.isDestroyed()){ServiceApk.clear(a);return;}
                working(false,"");
                if(a.gate.blocked() || !a.isResumedForSetup()){
                    ServiceApk.clear(a);
                    fail(t("请再次点按安装。","Tap install again to continue."));return;
                }
                try{a.startActivityForResult(ServiceApk.installIntent(a),INSTALL);}
                catch(RuntimeException e){ServiceApk.clear(a);fail(t("找不到系统安装器。","Cannot open the Android installer."));}
            });
        },"SSMCP-verify-installer").start();
    }

    private final class Probe implements ServiceConnection {
        boolean bound;
        final Runnable timeout=()->finish(false);
        void start(){
            try{
                bound=a.bindService(new Intent().setClassName(ServiceApk.PACKAGE,ServiceApk.PACKAGE+".Publisher"),
                        this,Context.BIND_AUTO_CREATE);
            }catch(SecurityException ignored){}
            if(bound)handler.postDelayed(timeout,10000);else finish(false);
        }
        @Override public void onServiceConnected(ComponentName name,IBinder binder){
            if(probe!=this)return;
            Message request=Message.obtain(null,CHECK_CLI);
            request.replyTo=new Messenger(new Handler(Looper.getMainLooper(),reply->{
                if(probe!=this || reply.what!=CHECK_CLI)return true;
                PackageInfo info=companion();
                boolean valid=info!=null && info.applicationInfo!=null && reply.sendingUid==info.applicationInfo.uid
                        && ServiceApk.trusted(a,info) && info.getLongVersionCode()>=ServiceApk.VERSION_CODE
                        && ServiceApk.validCli(info.versionName,reply.getData().getString("cliVersion",""));
                finish(valid);
                return true;
            }));
            try{new Messenger(binder).send(request);}catch(RemoteException e){finish(false);}
        }
        @Override public void onServiceDisconnected(ComponentName name){finish(false);}
        @Override public void onNullBinding(ComponentName name){finish(false);}
        @Override public void onBindingDied(ComponentName name){finish(false);}
        void detach(){
            handler.removeCallbacks(timeout);
            if(bound){a.unbindService(this);bound=false;}
            probe=null;
        }
        void finish(boolean valid){
            if(probe!=this)return;
            detach();
            if(valid)success(CLI);
            else fail(t("CLI 未通过运行检查，请启用扩展或重新安装。","The CLI check failed. Enable or reinstall the extension."));
        }
    }
}
