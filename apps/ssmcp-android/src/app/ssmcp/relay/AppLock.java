package app.ssmcp.relay;

import android.app.*;
import android.content.*;
import android.hardware.biometrics.*;
import android.os.*;
import android.view.*;
import android.widget.*;

/** Cover open dialogs until the system confirms identity. A sudo prompt swaps out its entire content instead. */
final class AppLock {
    private static final int CONFIRM = 4219;
    private final Surface host;
    private Dialog cover;
    private CancellationSignal prompt;
    private Runnable pending;
    private boolean resumed, verified, credential, inline;
    AppLock(Surface host){this.host=host;}
    static boolean enabled(Context context){
        return context.getSharedPreferences("appearance",0).getBoolean("lock",false);
    }
    void start(){
        if(!enabled(host)||verified||blocked()||host.isFinishing())return;
        host.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        if(host instanceof SudoActivity){
            inline=true;
            ((SudoActivity)host).showLock(this::unlock);
            return;
        }
        LinearLayout l=host.line(true);
        l.setBackgroundColor(host.bg);host.pad(l,28,28);l.setGravity(Gravity.CENTER);
        host.put(l,host.new Mark(false),host.dp(72),host.dp(72),0);host.space(l,38);
        host.add(l,host.button(host.lang("解锁 SSMCP","Unlock SSMCP"),true,this::unlock));
        host.space(l,12);
        host.add(l,host.button(host.lang("退出","Exit"),false,()->host.finishAffinity()));
        cover=new Dialog(host,android.R.style.Theme_Material_NoActionBar_Fullscreen);
        cover.setCancelable(false);
        cover.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        cover.setContentView(l);cover.show();
        cover.getWindow().setLayout(-1,-1);
    }
    void resume(){
        resumed=true;
        if(blocked() && !credential && prompt==null)unlock();
    }
    void pause(){resumed=false;}
    void stop(){
        if(credential)return;
        verified=false;cancel();
        if(!host.isChangingConfigurations()&&!host.isFinishing())start();
    }
    private void unlock(){
        confirm(()->{
            if(!resumed && !credential)return;
            verified=true;
            inline=false;
            if(cover!=null){cover.dismiss();cover=null;}
            host.afterUnlock();
        });
    }
    boolean blocked(){return inline||cover!=null;}
    void toggle(){
        boolean next=!enabled(host);
        confirm(()->{
            host.getSharedPreferences("appearance",0).edit().putBoolean("lock",next).apply();
            verified=true;
            if(next)host.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
            else if(host instanceof Main)host.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_SECURE);
            host.note(next?host.lang("已开启应用锁","App lock enabled"):host.lang("已关闭应用锁","App lock disabled"));
        });
    }
    private void confirm(Runnable done){
        if(prompt!=null||credential||host.isFinishing())return;
        KeyguardManager keyguard=host.getSystemService(KeyguardManager.class);
        if(keyguard==null||!keyguard.isDeviceSecure()){
            host.note(host.lang("请先在系统设置中启用锁屏密码","Set a screen lock in Android settings first"));
            return;
        }
        pending=done;
        BiometricPrompt.Builder b=new BiometricPrompt.Builder(host).setTitle(host.lang("验证身份","Confirm identity")).setSubtitle("SSMCP");
        if(Build.VERSION.SDK_INT>=30)b.setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG|BiometricManager.Authenticators.DEVICE_CREDENTIAL);
        else if(Build.VERSION.SDK_INT>=29)b.setDeviceCredentialAllowed(true);
        else b.setNegativeButton(host.lang("使用锁屏密码","Use screen lock"),host.getMainExecutor(),(d,i)->fallback());
        CancellationSignal signal=prompt=new CancellationSignal();
        try{
            b.build().authenticate(signal,host.getMainExecutor(),new BiometricPrompt.AuthenticationCallback(){
                @Override public void onAuthenticationSucceeded(BiometricPrompt.AuthenticationResult result){
                    if(prompt==signal&&!signal.isCanceled()&&resumed)success();
                }
                @Override public void onAuthenticationError(int code,CharSequence text){
                    if(prompt!=signal)return;
                    prompt=null;
                    if(Build.VERSION.SDK_INT==28&&code!=BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED
                            &&code!=BiometricPrompt.BIOMETRIC_ERROR_CANCELED)fallback();
                    else pending=null;
                }
            });
        }catch(RuntimeException unavailable){prompt=null; fallback();}
    }
    private void fallback(){
        prompt=null;
        if(credential||pending==null||!resumed)return;
        Intent i=host.getSystemService(KeyguardManager.class).createConfirmDeviceCredentialIntent("SSMCP",null);
        if(i==null)return;
        try{credential=true;host.startActivityForResult(i,CONFIRM);}
        catch(ActivityNotFoundException ex){credential=false;pending=null;}
    }
    void result(int code,int outcome){
        if(code!=CONFIRM||!credential)return;
        if(outcome==Activity.RESULT_OK)success();else pending=null;
        credential=false;
    }
    private void success(){
        Runnable done=pending;prompt=null;pending=null;
        if(done!=null&&!host.isDestroyed()&&!host.isFinishing())done.run();
    }
    private void cancel(){
        CancellationSignal old=prompt;prompt=null;pending=null;
        if(old!=null)old.cancel();
    }
    void destroy(){cancel();if(cover!=null)cover.dismiss();cover=null;}
}
