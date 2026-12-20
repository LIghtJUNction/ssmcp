package app.ssmcp.relay;

import android.app.KeyguardManager;
import android.content.*;
import android.net.Uri;
import android.os.*;
import android.text.*;
import android.text.method.DigitsKeyListener;
import android.util.Base64;
import android.view.*;
import android.view.inputmethod.*;
import android.widget.*;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.*;
import java.util.concurrent.*;
import org.json.*;

/** Only the request ID and a digest travel in the immutable intent. Approval always reads fresh data. */
public final class Review extends Surface {
    private static final Set<String> sending=ConcurrentHashMap.newKeySet();
    private final ExecutorService io=Executors.newSingleThreadExecutor();
    private final Handler main=new Handler(Looper.getMainLooper());
    private Relay relay;
    private String id,expected,epoch;
    private JSONObject item;
    private LinearLayout body;
    private TextView message,allow,deny;
    private EditText digits;
    private boolean busy,direct,started,done;
    private volatile boolean foreground;

    static void open(Context c,Relay r,JSONObject request){
        c.startActivity(intent(c,r,request,key(r,request),false));
    }
    static Intent intent(Context c,Relay r,JSONObject request,String fingerprint,boolean approve){
        Uri data=new Uri.Builder().scheme("ssmcp-local").authority("review")
                .appendPath(r.id).appendPath(fingerprint).build();
        return new Intent(c,Review.class).setData(data).setAction(approve?"approve":"review")
                .putExtra("request",request.optString("id"));
    }
    static boolean locked(Context c){
        KeyguardManager km=c.getSystemService(KeyguardManager.class);
        return km==null || km.isDeviceLocked() || km.isKeyguardLocked();
    }
    static boolean valid(JSONObject q){
        if(q==null || !(q.opt("id") instanceof String) || q.optString("id").isEmpty()
                || q.optString("id").length()>256 || q.optLong("expires_at")<=Relay.now()
                || q.optString("title").trim().isEmpty() || q.optString("title").length()>256
                || q.optString("detail").length()>4096) return false;
        String mode=q.optString("mode");
        return "tap".equals(mode) || ("number".equals(mode) && q.optInt("digits")>=2 && q.optInt("digits")<=12);
    }
    static String key(Relay r,JSONObject q){
        try {
            JSONArray identity=new JSONArray().put(r.id).put(r.endpoint).put(r.cacheEpoch());
            for(String field:new String[]{"id","mode","digits","title","detail","expires_at"})
                identity.put(q.optString(field));
            byte[] hash=MessageDigest.getInstance("SHA-256").digest(identity.toString().getBytes(StandardCharsets.UTF_8));
            return Base64.encodeToString(hash,Base64.URL_SAFE|Base64.NO_WRAP|Base64.NO_PADDING);
        } catch(NoSuchAlgorithmException impossible){ throw new AssertionError(impossible); }
    }

    @Override protected void onCreate(Bundle state){
        super.onCreate(state);
        if(!Setup.configured(this)){
            startActivity(new Intent(this,Main.class));
            finish();return;
        }
        Intent launch=getIntent();
        Uri data=launch.getData();
        List<String> parts=data==null ? Collections.emptyList() : data.getPathSegments();
        id=launch.getStringExtra("request");
        if(parts.size()!=2 || id==null || (relay=Relay.find(this,parts.get(0)))==null){
            note(lang("这台中继已移除","Relay removed"));finish();return;
        }
        expected=parts.get(1);
        epoch=relay.cacheEpoch();
        direct=!AppLock.enabled(this) && state==null && "approve".equals(launch.getAction()) && !locked(this)
                && (launch.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY)==0;
        launch.setAction("review");
        Window w=getWindow();
        w.addFlags(WindowManager.LayoutParams.FLAG_SECURE|WindowManager.LayoutParams.FLAG_DIM_BEHIND);
        w.setDimAmount(.36f);
        w.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        FrameLayout frame=new FrameLayout(this);
        frame.setOnClickListener(v->{if(!busy) finish();});
        frame.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        if(Build.VERSION.SDK_INT>=30){
            w.setDecorFitsSystemWindows(false);
            frame.setOnApplyWindowInsetsListener((v,insets)->{
                android.graphics.Insets s=insets.getInsets(WindowInsets.Type.systemBars()
                        |WindowInsets.Type.ime()|WindowInsets.Type.displayCutout());
                v.setPadding(s.left,s.top,s.right,s.bottom);
                return insets;
            });
        }
        ScrollView scroll=new ScrollView(this);
        scroll.setBackground(box(panel,28));scroll.setClipToOutline(true);
        body=line(true);
        body.setClickable(true);pad(body,24,26);
        scroll.addView(body);
        int width=Math.min(getResources().getDisplayMetrics().widthPixels-dp(20),dp(500));
        FrameLayout.LayoutParams params=new FrameLayout.LayoutParams(width,wrap,Gravity.BOTTOM|Gravity.CENTER_HORIZONTAL);
        params.setMargins(0,dp(10),0,dp(10));frame.addView(scroll,params);
        setContentView(frame);
        loading();
        enter(scroll);
    }

    @Override protected void onResume(){
        super.onResume();
        foreground=true;
        if(!gate.blocked())afterUnlock();
    }
    @Override void afterUnlock(){
        if(relay!=null && !started){started=true;load();}
    }
    private void loading(){
        body.removeAllViews();
        text(body,relay.origin,14,sub,true);
        space(body,14);text(body,lang("正在核对请求…","Checking request…"),20,ink,true);
    }
    private void load(){
        io.execute(()->{
            try{
                JSONObject fresh=fresh();
                runOnUiThread(()->{
                    if(!alive()) return;
                    item=fresh;
                    render();
                    if(direct && !locked(this) && "tap".equals(item.optString("mode"))) submit(true);
                    direct=false;
                });
            }catch(Exception e){
                runOnUiThread(()->{
                    if(!alive())return;
                    direct=false;
                    if(e instanceof Stale){expired();return;}
                    body.removeAllViews();
                    text(body,relay.origin,14,sub,true);space(body,14);
                    text(body,error(e),16,ink,false);space(body,20);
                    add(body,button(lang("重新加载","Reload"),true,()->{loading();load();}));
                });
            }
        });
    }
    private static final class Stale extends IOException {}
    private JSONObject fresh() throws Exception {
        if(!relay.current(epoch))throw new Stale();
        JSONObject current=Relay.request(relay.inbox().optJSONArray("requests"),id);
        if(!valid(current) || !expected.equals(key(relay,current)) || !relay.current(epoch)) throw new Stale();
        return current;
    }
    private boolean alive(){return !isFinishing() && !isDestroyed() && !done;}

    private void render(){
        body.removeAllViews();
        LinearLayout source=add(body,line(false));
        View shield=put(source,new Symbol("shield",blue),dp(42),dp(42),0);
        shield.setBackground(box(tint,16));space(source,12);
        put(source,type(relay.origin,14,ink,true),0,wrap,1);
        space(body,22);
        text(body,item.optString("title"),24,ink,true).setAccessibilityHeading(true);
        String detail=item.optString("detail");
        if(!detail.isEmpty()){
            space(body,10);text(body,detail,16,sub,false);
        }
        Date expiration=new Date(Math.min(item.optLong("expires_at"),Long.MAX_VALUE/1000L)*1000L);
        space(body,8);
        text(body,android.text.format.DateFormat.getTimeFormat(this).format(expiration)+lang(" 到期"," · expiry"),13,sub,false);
        if("number".equals(item.optString("mode"))){
            int n=item.optInt("digits");
            space(body,22);
            digits=add(body,input(n+lang(" 位数字"," digits")));
            digits.setContentDescription(lang("请输入设备上的 ","Enter the code on your device · ")+n+lang(" 位数字"," digits"));
            digits.setInputType(InputType.TYPE_CLASS_NUMBER);
            digits.setKeyListener(DigitsKeyListener.getInstance("0123456789"));
            digits.setFilters(new InputFilter[]{new InputFilter.LengthFilter(n)});
            digits.setGravity(Gravity.CENTER);digits.setTextSize(n<=6?25:19);
            digits.setLetterSpacing(n<=6?.16f:.04f);
            digits.setImeOptions(EditorInfo.IME_ACTION_DONE|EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
            digits.setOnEditorActionListener((v,action,event)->{
                if(action==EditorInfo.IME_ACTION_DONE || (event!=null && event.getKeyCode()==KeyEvent.KEYCODE_ENTER)){
                    if(event==null||event.getAction()==KeyEvent.ACTION_DOWN)submit(true);
                    return true;
                }
                return false;
            });
            digits.requestFocus();
            digits.post(()->{if(alive())getSystemService(InputMethodManager.class).showSoftInput(digits,0);});
        }
        message=text(body,"",14,red,false);
        message.setPadding(0,dp(12),0,0);message.setVisibility(View.GONE);
        message.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        space(body,24);
        LinearLayout actions=add(body,line(false));
        deny=put(actions,button(lang("拒绝","Deny"),false,()->submit(false)),0,wrap,1);
        deny.setTextColor(red);hit(deny,soft,28,()->submit(false));
        space(actions,12);
        allow=put(actions,button(lang("批准","Approve"),true,()->submit(true)),0,wrap,1);
        checkTime();
    }
    private void checkTime(){
        if(!alive())return;
        if(!busy && (!relay.current(epoch) || item.optLong("expires_at")<=Relay.now())){expired();return;}
        main.postDelayed(this::checkTime,1000);
    }
    private void expired(){
        done=true;
        Watch.dismiss(this,relay,expected);
        if(digits!=null) digits.setText("");
        body.removeAllViews();
        text(body,lang("请求已处理、变更或过期","This request has changed or expired"),20,ink,true);
        space(body,12);text(body,relay.origin,14,sub,false);
        space(body,20);add(body,button(lang("关闭","Close"),true,this::finish));
    }
    private void status(String s){
        message.setText(s);message.setVisibility(View.VISIBLE);
    }
    private void enabled(boolean enable){
        busy=!enable;
        for(View v:new View[]{allow,deny,digits}){
            if(v!=null){v.setEnabled(enable);v.setAlpha(enable?1f:.5f);}
        }
    }
    private void submit(boolean approve){
        if(!alive() || !foreground || gate.blocked() || busy || item==null) return;
        if(locked(this)){status(lang("请先解锁手机","Unlock your phone first"));return;}
        if(!relay.current(epoch) || item.optLong("expires_at")<=Relay.now()){expired();return;}
        String number=approve && digits!=null ? digits.getText().toString() : "";
        if(approve && digits!=null && number.length()!=item.optInt("digits")){
            status(lang("请输入完整的 ","Enter all ")+item.optInt("digits")+lang(" 位数字"," digits"));return;
        }
        if(!sending.add(expected)){status(lang("请求正在处理","Processing request"));return;}
        enabled(false);
        message.setVisibility(View.GONE);
        (approve?allow:deny).setText(lang("处理中…","Processing…"));
        io.execute(()->{
            try{
                JSONObject current=fresh();
                if(!foreground || gate.blocked() || isFinishing() || isDestroyed() || locked(this))
                    throw new IOException(lang("请解锁后重新确认","Unlock and confirm again"));
                relay.decide(current,approve,number,epoch);
                Watch.dismiss(this,relay,expected);
                runOnUiThread(()->{
                    if(!alive())return;
                    done=true;
                    if(digits!=null)digits.setText("");
                    note(approve?lang("已批准","Approved"):lang("已拒绝","Denied"));
                    finish();
                });
            }catch(Exception e){
                runOnUiThread(()->{
                    if(!alive())return;
                    if(e instanceof Stale){expired();return;}
                    enabled(true);
                    deny.setText(lang("拒绝","Deny"));allow.setText(lang("批准","Approve"));
                    if(digits!=null)digits.setText("");
                    status(error(e));
                });
            }finally{sending.remove(expected);}
        });
    }
    @Override protected void onPause(){foreground=false;direct=false;super.onPause();}
    @Override protected void onDestroy(){
        main.removeCallbacksAndMessages(null);
        io.shutdown();
        if(digits!=null)digits.setText("");
        super.onDestroy();
    }
}
