package app.ssmcp.relay;

import android.graphics.Typeface;
import android.hardware.biometrics.BiometricManager;
import android.hardware.biometrics.BiometricPrompt;
import android.os.*;
import android.view.*;
import android.widget.*;
import java.util.concurrent.*;

/** Local approval for exactly one invocation, separate from app unlock and relay reviews. */
public final class SudoActivity extends Surface {
    private final ExecutorService io=Executors.newSingleThreadExecutor();
    private final Handler main=new Handler(Looper.getMainLooper());
    private String id,mode;
    private LinearLayout body;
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
        ScrollView scroll=new ScrollView(this);
        scroll.setBackgroundColor(bg);
        if(Build.VERSION.SDK_INT>=30){
            scroll.setOnApplyWindowInsetsListener((v,insets)->{
                android.graphics.Insets bars=insets.getInsets(WindowInsets.Type.systemBars()|WindowInsets.Type.displayCutout());
                v.setPadding(bars.left,bars.top,bars.right,bars.bottom);
                return insets;
            });
        }
        body=line(true);pad(body,24,32);scroll.addView(body);
        text(body,lang("正在核对命令…","Checking command…"),18,ink,true);
        setContentView(scroll);
        main.postDelayed(()->answer(false),45000);
    }

    @Override protected void onResume(){
        super.onResume();
        resumed=true;
        if(!gate.blocked())afterUnlock();
    }
    @Override void afterUnlock(){
        if(done||isFinishing()||isDestroyed())return;
        if(verified){answer(true);return;}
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
                render();
            });
        });
    }

    private void render(){
        body.removeAllViews();
        text(body,"SSMCP   /   sudo",15,blue,true);
        space(body,24);
        title(body,lang("允许以 root 运行？","Run as root?"));
        space(body,12);
        text(body,lang("仅批准本次命令。请核对程序和全部参数。","Review the program and every argument. Approval applies once."),16,sub,false);
        space(body,24);
        TextView argv=text(body,request.command,15,ink,false);
        argv.setTextDirection(View.TEXT_DIRECTION_LTR);
        argv.setTypeface(Typeface.MONOSPACE);
        argv.setBackground(box(soft,14));pad(argv,16,16);
        space(body,28);
        TextView allow=add(body,button(lang("验证并允许一次","Verify and allow once"),true,this::verify));
        allow.setFilterTouchesWhenObscured(true);
        space(body,12);
        add(body,button(lang("拒绝","Deny"),false,()->answer(false)));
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
