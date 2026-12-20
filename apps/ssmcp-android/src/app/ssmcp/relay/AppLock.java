package app.ssmcp.relay;

import android.app.*;
import android.content.*;
import android.hardware.biometrics.*;
import android.os.*;
import android.provider.Settings;
import android.text.*;
import android.view.*;
import android.view.inputmethod.EditorInfo;
import android.widget.*;
import java.util.Arrays;
import java.util.ArrayList;
import static app.ssmcp.relay.AppLockPolicy.*;
import java.util.concurrent.*;
import java.util.function.Consumer;

/** Local UI lock. It never changes relay credentials or the publisher service. */
final class AppLock {
    private static final int CONFIRM=4219;
    private static final ExecutorService PIN_IO=Executors.newSingleThreadExecutor();
    private final Surface host;
    private final ArrayList<Runnable> deferred=new ArrayList<>();
    private volatile Dialog cover;
    private Dialog pinDialog;
    private CancellationSignal prompt;
    private Runnable pending;
    private boolean resumed, verified, credential, authenticated, autoAttempted;
    private volatile boolean inline;
    AppLock(Surface host){this.host=host;}
    private static SharedPreferences prefs(Context c){return c.getSharedPreferences("appearance",0);}
    private static String mode(Context c){
        // Preserve the existing opt-in lock on upgrade. New installations remain unlocked.
        return AppLockPolicy.mode(prefs(c).getBoolean("lock",false),prefs(c).getString("lock_mode",null));
    }
    static boolean enabled(Context context){return !OFF.equals(mode(context));}
    static String description(Surface host){
        String m=mode(host);
        return OFF.equals(m)?host.lang("已关闭","Off"):PIN.equals(m)?host.lang("PIN 解锁","PIN"):
                BIOMETRIC.equals(m)?host.lang("仅生物识别","Biometrics only"):
                host.lang("生物识别或系统锁屏验证","Biometrics or screen lock");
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
        if(authenticated)complete();
        if(blocked()&&!credential&&prompt==null&&pinDialog==null&&!autoAttempted){autoAttempted=true;unlock();}
    }
    void pause(){resumed=false;}
    void stop(){
        if(credential)return;
        verified=false;autoAttempted=false;cancel();
        if(!host.isChangingConfigurations()&&!host.isFinishing())start();
    }
    private void unlock(){
        if(!resumed||!blocked())return;
        confirmCurrent(()->{
            if(!resumed)return;
            verified=true;inline=false;
            if(cover!=null){cover.dismiss();cover=null;}
            host.afterUnlock();
            ArrayList<Runnable> ready=new ArrayList<>(deferred);deferred.clear();
            for(Runnable action:ready)if(!host.isFinishing()&&!host.isDestroyed())action.run();
        });
    }
    boolean blocked(){return inline||cover!=null;}
    void whenUnlocked(Runnable action){if(blocked())deferred.add(action);else action.run();}
    void configure(){
        if(blocked()||!resumed||host.isFinishing())return;
        LinearLayout l=host.line(true);
        host.text(l,host.lang("应用锁","App lock"),23,host.ink,true);
        host.space(l,10);
        host.text(l,host.lang("保护本机 SSMCP 界面及审批。不会影响后台发布服务。","Protect the local SSMCP interface and approvals. Background publishing is unaffected."),14,host.sub,false);
        host.space(l,12);
        Dialog d=host.sheet(l);
        String current=mode(host);
        host.row(l,OFF.equals(current)?"yes":"lock",host.lang("关闭","Off"),OFF.equals(current)?host.lang("当前设置","Current setting"):null,host.sub,()->{
            d.dismiss();if(!OFF.equals(current))confirmCurrent(()->save(OFF,null));
        });
        host.row(l,PIN.equals(current)?"yes":"key",host.lang("PIN","PIN"),PIN.equals(current)?host.lang("当前设置 · 更改 PIN","Current setting · Change PIN"):host.lang("独立的 6–12 位数字 PIN","Separate 6–12 digit PIN"),host.blue,()->{
            d.dismiss();confirmCurrent(()->showPin(true,record->save(PIN,record)));
        });
        if(Build.VERSION.SDK_INT>=30||BIOMETRIC.equals(current))host.row(l,BIOMETRIC.equals(current)?"yes":"shield",host.lang("仅生物识别","Biometrics only"),BIOMETRIC.equals(current)?host.lang("当前设置","Current setting"):host.lang("强生物识别，无锁屏密码后备","Strong biometrics, no screen lock fallback"),host.blue,()->{
            d.dismiss();if(!BIOMETRIC.equals(current))confirmCurrent(()->confirmDevice(true,()->save(BIOMETRIC,null)));
        });
        host.row(l,DEVICE.equals(current)?"yes":"shield",host.lang("生物识别或系统锁屏验证","Biometrics or screen lock"),DEVICE.equals(current)?host.lang("当前设置","Current setting"):host.lang("保留系统 PIN、图案或密码后备","Allow system PIN, pattern, or password as fallback"),host.blue,()->{
            d.dismiss();if(!DEVICE.equals(current))confirmCurrent(()->confirmDevice(false,()->save(DEVICE,null)));
        });
    }
    private void save(String next,String record){
        if(!resumed||blocked()||host.isFinishing())return;
        SharedPreferences.Editor e=clearAttempts(prefs(host).edit().putBoolean("lock",!OFF.equals(next)).putString("lock_mode",next));
        if(PIN.equals(next))e.putString("lock_pin",record);else e.remove("lock_pin");
        if(!e.commit()){host.note(host.lang("无法保存应用锁设置","Could not save app lock settings"));return;}
        verified=true;
        if(!OFF.equals(next))host.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        else if(host instanceof Main)host.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_SECURE);
        host.note(host.lang("应用锁设置已保存","App lock settings saved"));
    }
    private void confirmCurrent(Runnable done){
        String m=mode(host);
        if(OFF.equals(m)){if(resumed)done.run();}
        else if(PIN.equals(m))showPin(false,ignored->done.run());
        else confirmDevice(BIOMETRIC.equals(m),done);
    }
    private EditText pinInput(String hint){
        EditText input=host.input(hint);
        input.setInputType(InputType.TYPE_CLASS_NUMBER|InputType.TYPE_NUMBER_VARIATION_PASSWORD);
        input.setFilters(new InputFilter[]{new InputFilter.LengthFilter(12)});
        input.setImeOptions(EditorInfo.IME_ACTION_DONE|EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
        input.setFilterTouchesWhenObscured(true);
        return input;
    }
    private static char[] read(EditText input){
        Editable text=input.getText();char[] result=new char[text.length()];text.getChars(0,text.length(),result,0);return result;
    }
    private void showPin(boolean setup,Consumer<String> done){
        if(pinDialog!=null||prompt!=null||credential||!resumed||host.isFinishing())return;
        LinearLayout body=host.line(true);host.pad(body,24,8);
        EditText first=host.add(body,pinInput(host.lang("输入 PIN","Enter PIN")));
        EditText repeat=setup?host.add(body,pinInput(host.lang("再次输入 PIN","Confirm PIN"))):null;
        AlertDialog d=new AlertDialog.Builder(host)
                .setTitle(setup?host.lang("设置应用 PIN","Set app PIN"):host.lang("验证应用 PIN","Verify app PIN"))
                .setView(body).setNegativeButton(host.lang("取消","Cancel"),null)
                .setPositiveButton(host.lang("确认","Confirm"),null).create();
        pinDialog=d;
        d.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        d.setOnDismissListener(v->{first.getText().clear();if(repeat!=null)repeat.getText().clear();if(pinDialog==d)pinDialog=null;});
        d.show();
        d.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE|WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        Button submit=d.getButton(AlertDialog.BUTTON_POSITIVE);submit.setFilterTouchesWhenObscured(true);
        Runnable attempt=()->{
            if(!submit.isEnabled()||pinDialog!=d||!resumed)return;
            char[] pin=read(first);
            if(!PinCredential.valid(pin)){
                Arrays.fill(pin,'\0');first.setError(host.lang("请输入 6–12 位数字","Enter 6–12 digits"));return;
            }
            if(setup){
                char[] again=read(repeat);boolean equal=Arrays.equals(pin,again);Arrays.fill(again,'\0');
                if(!equal){Arrays.fill(pin,'\0');repeat.setError(host.lang("两次 PIN 不一致","PINs do not match"));return;}
            }
            submit.setEnabled(false);first.setEnabled(false);if(repeat!=null)repeat.setEnabled(false);
            first.getText().clear();if(repeat!=null)repeat.getText().clear();
            PIN_IO.execute(()->{
                String record=null;long retry=0;boolean ok=false;
                try{
                    if(setup){record=PinCredential.create(pin);ok=true;}
                    else{retry=verifyPin(pin);ok=retry==0;}
                }catch(Exception failure){retry=-2;}
                finally{Arrays.fill(pin,'\0');}
                final String result=record;final long wait=retry;final boolean accepted=ok;
                host.runOnUiThread(()->{
                    if(pinDialog!=d||host.isFinishing()||host.isDestroyed())return;
                    if(!resumed){pinDialog=null;d.dismiss();return;}
                    if(accepted){pinDialog=null;d.dismiss();done.accept(result);return;}
                    submit.setEnabled(true);first.setEnabled(true);if(repeat!=null)repeat.setEnabled(true);
                    first.setError(wait>0?host.lang("请稍后重试（秒）：","Try again in seconds: ")+((wait+999)/1000):
                            wait==-2?host.lang("无法验证 PIN","Could not verify PIN"):host.lang("PIN 不正确","Incorrect PIN"));
                    first.requestFocus();
                });
            });
        };
        submit.setOnClickListener(v->attempt.run());
        (repeat==null?first:repeat).setOnEditorActionListener((v,action,event)->{
            if(action==EditorInfo.IME_ACTION_DONE){attempt.run();return true;}return false;
        });
        first.requestFocus();
    }
    private static SharedPreferences.Editor clearAttempts(SharedPreferences.Editor e){
        return e.remove("lock_pin_failures").remove("lock_pin_until").remove("lock_pin_elapsed_until").remove("lock_pin_boot");
    }
    private int bootCount(){
        try{return Settings.Global.getInt(host.getContentResolver(),Settings.Global.BOOT_COUNT,-1);}
        catch(RuntimeException unavailable){return -1;}
    }
    /** Runs serially even if the caller closes a dialog or restarts an Activity mid-attempt. */
    private long verifyPin(char[] pin)throws Exception{
        SharedPreferences p=prefs(host);
        long now=System.currentTimeMillis(),elapsed=SystemClock.elapsedRealtime();
        int boot=bootCount();
        long remaining=AppLockPolicy.remaining(now,elapsed,boot,p.getLong("lock_pin_until",0L),
                p.getLong("lock_pin_elapsed_until",0L),p.getInt("lock_pin_boot",-1));
        if(remaining>0)return remaining;
        if(!PIN.equals(mode(host)))return -2;
        // Persist the attempt before doing expensive work so closing the UI doesn't bypass the limit.
        int failures=AppLockPolicy.nextFailures(p.getInt("lock_pin_failures",0));
        long delay=PinCredential.delayMillis(failures);
        if(!p.edit().putInt("lock_pin_failures",failures).putLong("lock_pin_until",now+delay)
                .putLong("lock_pin_elapsed_until",elapsed+delay).putInt("lock_pin_boot",boot).commit())return -2;
        if(PinCredential.matches(pin,p.getString("lock_pin",null))){
            if(!clearAttempts(p.edit()).commit())return -2;
            return 0;
        }
        return delay>0?delay:-1;
    }
    private void confirmDevice(boolean strict,Runnable done){
        if(prompt!=null||credential||pinDialog!=null||!resumed||host.isFinishing())return;
        KeyguardManager keyguard=host.getSystemService(KeyguardManager.class);
        if(keyguard==null||!keyguard.isDeviceSecure()){
            host.note(host.lang("请先在系统设置中启用锁屏密码","Set a screen lock in Android settings first"));
            return;
        }
        if(strict&&Build.VERSION.SDK_INT<30){host.note(host.lang("仅生物识别需要 Android 11 或更新版本","Biometrics only requires Android 11 or newer"));return;}
        pending=done;
        BiometricPrompt.Builder b=new BiometricPrompt.Builder(host).setTitle(host.lang("验证身份","Confirm identity")).setSubtitle("SSMCP");
        if(strict){
            if(Build.VERSION.SDK_INT>=30)b.setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG);
            b.setNegativeButton(host.lang("取消","Cancel"),host.getMainExecutor(),(d,i)->{pending=null;prompt=null;});
        }else if(Build.VERSION.SDK_INT>=30)b.setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG|BiometricManager.Authenticators.DEVICE_CREDENTIAL);
        else if(Build.VERSION.SDK_INT>=29)b.setDeviceCredentialAllowed(true);
        else b.setNegativeButton(host.lang("使用锁屏密码","Use screen lock"),host.getMainExecutor(),(d,i)->fallback());
        CancellationSignal signal=prompt=new CancellationSignal();
        try{
            b.build().authenticate(signal,host.getMainExecutor(),new BiometricPrompt.AuthenticationCallback(){
                @Override public void onAuthenticationSucceeded(BiometricPrompt.AuthenticationResult result){
                    if(prompt!=signal||signal.isCanceled())return;
                    if(strict&&Build.VERSION.SDK_INT>=30&&result.getAuthenticationType()!=BiometricPrompt.AUTHENTICATION_RESULT_TYPE_BIOMETRIC){prompt=null;pending=null;return;}
                    success();
                }
                @Override public void onAuthenticationError(int code,CharSequence text){
                    if(prompt!=signal)return;
                    prompt=null;
                    if(!strict&&Build.VERSION.SDK_INT==28&&code!=BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED
                            &&code!=BiometricPrompt.BIOMETRIC_ERROR_CANCELED)fallback();
                    else{pending=null;if(strict&&code!=BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED&&code!=BiometricPrompt.BIOMETRIC_ERROR_CANCELED)host.note(text.toString());}
                }
            });
        }catch(RuntimeException unavailable){prompt=null;if(strict){pending=null;host.note(host.lang("生物识别不可用","Biometrics unavailable"));}else fallback();}
    }
    private void fallback(){
        prompt=null;
        if(credential||pending==null||!resumed)return;
        KeyguardManager kg=host.getSystemService(KeyguardManager.class);
        Intent i=kg==null?null:kg.createConfirmDeviceCredentialIntent("SSMCP",null);
        if(i==null){pending=null;return;}
        try{credential=true;host.startActivityForResult(i,CONFIRM);}
        catch(ActivityNotFoundException ex){credential=false;pending=null;}
    }
    void result(int code,int outcome){
        if(code!=CONFIRM||!credential)return;
        credential=false;
        if(outcome==Activity.RESULT_OK)success();else pending=null;
    }
    private void success(){prompt=null;authenticated=true;if(resumed)complete();}
    private void complete(){
        Runnable done=pending;pending=null;authenticated=false;
        if(done!=null&&!host.isDestroyed()&&!host.isFinishing())done.run();
    }
    private void cancel(){
        CancellationSignal old=prompt;prompt=null;pending=null;authenticated=false;
        if(old!=null)old.cancel();
        if(pinDialog!=null){Dialog d=pinDialog;pinDialog=null;d.dismiss();}
    }
    void destroy(){cancel();deferred.clear();if(cover!=null)cover.dismiss();cover=null;}
}
