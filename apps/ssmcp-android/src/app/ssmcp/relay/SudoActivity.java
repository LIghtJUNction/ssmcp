package app.ssmcp.relay;

import android.hardware.biometrics.BiometricManager;
import android.hardware.biometrics.BiometricPrompt;
import android.os.*;
import android.view.*;
import java.util.concurrent.*;

/** Local approval for exactly one invocation, separate from app unlock and relay reviews. */
public final class SudoActivity extends Surface {
    private final ExecutorService io=Executors.newSingleThreadExecutor();
    private final Handler main=new Handler(Looper.getMainLooper());
    private String id,mode;
    private SudoCard card;
    private volatile SudoRequest request;
    private CancellationSignal prompt;
    private boolean started,resumed,verified,done;

    @Override protected void onCreate(Bundle state){
        super.onCreate(state);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        id=getIntent().getStringExtra("request");
        mode=getIntent().getStringExtra("mode");
        if(!SudoRequest.valid(id,mode)){finish();return;}
        if(!Setup.rootMode(this)){
            note(lang("请先在 SSMCP 中选择 Root 模式","Select Root mode in SSMCP first"));
            finish();return;
        }
        card=new SudoCard(this);
        card.checking();
        setContentView(card);
        card.sizeWindow();
        main.postDelayed(()->answer(false),45000);
    }

    void showLock(Runnable unlock){
        // Detach the command even if a late read finishes while the app is locked.
        SudoCard lock=new SudoCard(this);
        lock.locked(unlock,this::finish);
        setContentView(lock);
    }

    @Override protected void onResume(){
        super.onResume();
        resumed=true;
        if(!gate.blocked())afterUnlock();
    }
    @Override void afterUnlock(){
        if(done||isFinishing()||isDestroyed())return;
        if(verified){answer(true);return;}
        if(card.getParent()==null)setContentView(card);
        if(started)return;
        started=true;
        io.execute(()->{
            request=ModuleControl.sudoRequest(id,mode);
            runOnUiThread(()->{
                if(done||isFinishing()||isDestroyed())return;
                if(request==null){
                    note(lang("请求已失效或无法读取","Request expired or unavailable"));
                    finish();return;
                }
                if(Build.VERSION.SDK_INT<30){
                    note(lang("验证 sudo 需要 Android 11 或更高版本","sudo verification requires Android 11 or later"));
                    answer(false);return;
                }
                card.review(request.command,mode,this::verify,()->answer(false));
            });
        });
    }

    private void verify(){
        if(done||prompt!=null||!resumed||gate.blocked()||Review.locked(this))return;
        int bio=BiometricManager.Authenticators.BIOMETRIC_STRONG;
        int pin=BiometricManager.Authenticators.DEVICE_CREDENTIAL;
        int allowed="biometric".equals(mode)?bio:"credential".equals(mode)?pin:bio|pin;
        CancellationSignal signal=prompt=new CancellationSignal();
        try{
            BiometricPrompt.Builder builder=new BiometricPrompt.Builder(this)
                    .setTitle(lang("允许本次 sudo 命令","Allow this sudo command"))
                    .setSubtitle("SSMCP").setAllowedAuthenticators(allowed).setConfirmationRequired(true);
            if(allowed==bio)builder.setNegativeButton(lang("取消","Cancel"),getMainExecutor(),(d,i)->answer(false));
            builder.build().authenticate(signal,getMainExecutor(),new BiometricPrompt.AuthenticationCallback(){
                @Override public void onAuthenticationSucceeded(BiometricPrompt.AuthenticationResult result){
                    if(done||prompt!=signal||signal.isCanceled()||isFinishing()||isDestroyed())return;
                    int type=result.getAuthenticationType();
                    verified=(type==BiometricPrompt.AUTHENTICATION_RESULT_TYPE_BIOMETRIC && (allowed&bio)!=0)
                            || (type==BiometricPrompt.AUTHENTICATION_RESULT_TYPE_DEVICE_CREDENTIAL && (allowed&pin)!=0);
                    if(!verified)answer(false);
                    else if(resumed&&!gate.blocked())answer(true);
                }
                @Override public void onAuthenticationError(int code,CharSequence error){
                    if(done||prompt!=signal)return;
                    note(error.toString());answer(false);
                }
            });
        }catch(RuntimeException unavailable){
            note(lang("无法使用指定的验证方式","Requested authentication unavailable"));answer(false);
        }
    }

    private void answer(boolean approve){
        if(done||isDestroyed())return;
        done=true;
        boolean allow=approve && verified && resumed && !isFinishing() && !gate.blocked()
                && Setup.rootMode(this) && !Review.locked(this);
        io.execute(()->{
            if(request!=null && !ModuleControl.sudoReply(request,allow) && allow)
                runOnUiThread(()->note(lang("请求已失效或无法送达","Request expired or reply failed")));
        });
        finish();
    }
    @Override protected void onPause(){resumed=false;super.onPause();}
    @Override protected void onDestroy(){
        main.removeCallbacksAndMessages(null);
        if(prompt!=null)prompt.cancel();
        if(!done&&isFinishing())io.execute(()->{
            if(request!=null)ModuleControl.sudoReply(request,false);
        });
        io.shutdown();
        super.onDestroy();
    }
}
