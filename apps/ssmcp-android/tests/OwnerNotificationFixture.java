package app.ssmcp.relay;

import android.app.*;
import android.content.*;
import android.os.*;
import android.view.*;
import android.widget.*;
import org.json.JSONObject;
import java.lang.reflect.*;
import java.net.*;
import java.util.concurrent.atomic.AtomicReference;

/** Disposable Android instrumentation. Browser navigation is intercepted, never auto-approved. */
public final class OwnerNotificationFixture extends Instrumentation {
    private static final String TAG="SSMCPNoticeFixture", ORIGIN="http://127.0.0.1:18777";
    interface Check{void run()throws Exception;}
    interface Condition{boolean get()throws Exception;}
    private String run;
    @Override public void onCreate(Bundle b){super.onCreate(b);run=b.getString("run");start();}
    @Override public void onStart(){
        try{test();android.util.Log.i(TAG,"PASS "+run);finish(Activity.RESULT_OK,new Bundle());}
        catch(Throwable t){android.util.Log.e(TAG,"FAIL "+run,t);finish(Activity.RESULT_CANCELED,new Bundle());}
    }
    private void ui(Check action)throws Exception{
        Throwable[] failed={null};runOnMainSync(()->{try{action.run();}catch(Throwable t){failed[0]=t;}});
        if(failed[0]!=null)throw new AssertionError(failed[0]);
    }
    private void waitFor(Condition c,String why)throws Exception{
        for(int i=0;i<100;i++){boolean[] ready={false};ui(()->ready[0]=c.get());if(ready[0])return;Thread.sleep(100);}
        throw new AssertionError(why);
    }
    private static Object field(Object target,String name)throws Exception{
        Field f=target.getClass().getDeclaredField(name);f.setAccessible(true);return f.get(target);
    }
    private static void set(Object target,String name,Object value)throws Exception{
        Field f=target.getClass().getDeclaredField(name);f.setAccessible(true);f.set(target,value);
    }
    private static Object call(Object target,String name,Class<?>[] types,Object... args)throws Exception{
        Method m=target.getClass().getDeclaredMethod(name,types);m.setAccessible(true);return m.invoke(target,args);
    }
    private static void require(boolean ok,String why){if(!ok)throw new AssertionError(why);}
    private static View text(View v,String value){
        if(v instanceof TextView && ((TextView)v).getText().toString().contains(value))return v;
        if(v instanceof ViewGroup)for(int i=0;i<((ViewGroup)v).getChildCount();i++){
            View found=text(((ViewGroup)v).getChildAt(i),value);if(found!=null)return found;
        }
        return null;
    }
    private static View queue(Main main)throws Exception{return (View)field(main,"queue");}
    private static View row(Main main,String value)throws Exception{
        View q=queue(main);if(q==null)return null;
        View v=text(q,value);while(v!=null&&!v.isClickable())v=v.getParent() instanceof View?(View)v.getParent():null;
        return v;
    }
    private static JSONObject grant(String mcp,String owner)throws Exception{
        return new JSONObject().put("access_token",mcp).put("management_token",owner)
                .put("ssmcp_management_endpoint",ORIGIN+"/oauth/mobile");
    }
    private static void markHandled()throws Exception{
        HttpURLConnection c=(HttpURLConnection)new URL(ORIGIN+"/__fixture/handled").openConnection();
        try{c.setRequestProperty("Authorization","Bearer fixture-owner");require(c.getResponseCode()==200,"fixture state change");}
        finally{c.disconnect();}
    }
    private void test()throws Exception{
        Context ctx=getTargetContext();
        require(Relay.all(ctx).isEmpty(),"fixture starts empty");
        ctx.getSharedPreferences("appearance",0).edit().putInt("language",2).commit();
        Relay a=Relay.draft(ctx,ORIGIN+"/mcp","A",null,false);
        a.store(grant("demo","fixture-owner"),false,false);
        Relay b=Relay.draft(ctx,ORIGIN+"/mcp","B",null,true);
        b.store(grant("demo2","fixture-owner2"),false,true);
        a.select();
        Main main=(Main)startActivitySync(new Intent(ctx,Main.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        ui(()->{
            Setup setup=(Setup)field(main,"setup");
            if(setup!=null){setup.close();set(main,"setup",null);}
            call(main,"openRelay",new Class[]{Bundle.class},(Object)null);
            call(main,"home",new Class[]{int.class},2);
        });
        waitFor(()->queue(main)!=null && text(queue(main),"A resource authorization")!=null,"A notice loaded");
        final View[] stale={null};final Object[] page={null};
        ui(()->{
            page[0]=field(main,"activePage");stale[0]=row(main,"My grants and revocation");
            require(stale[0]!=null,"grant entry visible");
            require(text(queue(main),"duplicate device")==null,"duplicate device filtered");
            require(text(queue(main),"Pending review")!=null,"pending resource state");
            require((Boolean)call(main,"ownerNoticeContext",new Class[]{page[0].getClass(),Relay.class},page[0],a),"A current");
        });
        // Same relay, different account. A remains logged in, but its captured
        // grant row must not be allowed to launch in B's context.
        ui(()->{call(main,"choose",new Class[]{Relay.class},b);call(main,"home",new Class[]{int.class},2);});
        waitFor(()->queue(main)!=null && text(queue(main),"In-app resource notices are disabled")!=null,"B disabled state");
        ui(()->{
            require(a.active(),"A retained");
            require(text(queue(main),"A resource authorization")==null,"no cross-account notice");
            require(row(main,"My grants and revocation")!=null,"grant link survives notices disabled");
            require(!(Boolean)call(main,"ownerNoticeContext",new Class[]{page[0].getClass(),Relay.class},page[0],a),"A stale context rejected");
            stale[0].performClick();
        });
        // Return A, then let its unchanged synthetic response expire in background.
        ui(()->{call(main,"choose",new Class[]{Relay.class},a);call(main,"home",new Class[]{int.class},2);});
        waitFor(()->queue(main)!=null && text(queue(main),"A resource authorization")!=null,"A reloaded");
        ui(()->require(main.moveTaskToBack(true),"background"));
        waitFor(()->!main.isResumedForSetup(),"paused");
        Thread.sleep(6500);
        ctx.startActivity(new Intent(ctx,Main.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK|Intent.FLAG_ACTIVITY_REORDER_TO_FRONT));
        waitFor(()->main.isResumedForSetup() && queue(main)!=null && text(queue(main),"Expired")!=null,"expired after resume");
        // A real browser handoff must be explicit; inspect the scoped target
        // with an ActivityMonitor rather than launching any outside site.
        AtomicReference<Intent> seen=new AtomicReference<>();
        ActivityMonitor monitor=new ActivityMonitor(){
            @Override public ActivityResult onStartActivity(Intent intent){
                if(Intent.ACTION_VIEW.equals(intent.getAction()) && (ORIGIN+"/account/grants").equals(intent.getDataString())){
                    seen.set(new Intent(intent));return new ActivityResult(Activity.RESULT_CANCELED,null);
                }
                return null;
            }
        };
        addMonitor(monitor);
        ui(()->row(main,"My grants and revocation").performClick());
        // On emulators without a Custom Tabs browser the existing app asks
        // explicitly before opening. Use the fixture's active accessibility UI.
        for(int i=0;i<20&&seen.get()==null;i++){
            android.view.accessibility.AccessibilityNodeInfo root=getUiAutomation().getRootInActiveWindow();
            if(root!=null)for(android.view.accessibility.AccessibilityNodeInfo node:root.findAccessibilityNodeInfosByText("Open browser")){
                if(node.isClickable())node.performAction(android.view.accessibility.AccessibilityNodeInfo.ACTION_CLICK);
            }
            Thread.sleep(100);
        }
        removeMonitor(monitor);
        require(seen.get()!=null && seen.get().getDataString().equals(ORIGIN+"/account/grants"),"same relay browser grant review");
        require(!seen.get().toUri(0).contains("fixture-owner"),"no bearer in browser handoff");
        markHandled(); // fixture-only server state, no real automatic approval.
        ui(()->call(main,"reloadInbox",new Class[]{}));
        waitFor(()->queue(main)!=null&&text(queue(main),"Handled")!=null,"handled state refresh");
        ui(()->main.finish());
    }
}
