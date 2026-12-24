package app.ssmcp.relay;

import android.app.*;
import android.content.*;
import android.graphics.drawable.BitmapDrawable;
import android.os.*;
import android.net.Uri;
import android.view.*;
import android.widget.*;
import org.json.JSONObject;
import java.io.File;
import java.lang.reflect.*;

/** Real Android instrumentation, isolated account grants, viewer and document result. */
public final class ImagePreviewFixture extends Instrumentation {
    private static final String TAG="SSMCPPreviewFixture";
    private static final String ENDPOINT="http://127.0.0.1:18777/mcp";
    private static final String DIR="/_hosts/light/preview-fixture/";
    private String run;
    interface Check{void run()throws Exception;}
    interface Condition{boolean get()throws Exception;}
    @Override public void onCreate(Bundle args){
        super.onCreate(args);run=args.getString("run");start();
    }
    @Override public void onStart(){
        try{test();android.util.Log.i(TAG,"PASS "+run);finish(Activity.RESULT_OK,new Bundle());}
        catch(Throwable t){android.util.Log.e(TAG,"FAIL "+run,t);finish(Activity.RESULT_CANCELED,new Bundle());}
    }
    private void ui(Check action)throws Exception{
        final Throwable[] failure={null};
        runOnMainSync(()->{try{action.run();}catch(Throwable t){failure[0]=t;}});
        if(failure[0]!=null)throw new AssertionError(failure[0]);
    }
    private void waitFor(Condition test,String message)throws Exception{
        for(int i=0;i<80;i++){
            final boolean[] ready={false};ui(()->ready[0]=test.get());
            if(ready[0])return;
            Thread.sleep(100);
        }
        throw new AssertionError(message);
    }
    private static Object field(Object target,String name)throws Exception{
        Field f=target.getClass().getDeclaredField(name);f.setAccessible(true);return f.get(target);
    }
    private static Object method(Object target,String name,Class<?>[] types,Object... args)throws Exception{
        Method m=target.getClass().getDeclaredMethod(name,types);m.setAccessible(true);return m.invoke(target,args);
    }
    private static void setField(Object target,String name,Object value)throws Exception{
        Field f=target.getClass().getDeclaredField(name);f.setAccessible(true);f.set(target,value);
    }
    private static void require(boolean ok,String message){if(!ok)throw new AssertionError(message);}
    private static Workbench.Pane pane(Workbench desk)throws Exception{return (Workbench.Pane)field(desk,"imagePreview");}
    private static ImageView previewImage(View v){
        if(v instanceof ImageView&&((ImageView)v).getDrawable() instanceof BitmapDrawable)return (ImageView)v;
        if(v instanceof ViewGroup)for(int i=0;i<((ViewGroup)v).getChildCount();i++){
            ImageView child=previewImage(((ViewGroup)v).getChildAt(i));if(child!=null)return child;
        }
        return null;
    }
    private static TextView download(View v){
        if(v instanceof TextView){
            String value=((TextView)v).getText().toString();
            if(value.equals("Download")||value.equals("下载"))return (TextView)v;
        }
        if(v instanceof ViewGroup)for(int i=0;i<((ViewGroup)v).getChildCount();i++){
            TextView child=download(((ViewGroup)v).getChildAt(i));if(child!=null)return child;
        }
        return null;
    }
    private static boolean textContains(View v,String text){
        if(v instanceof TextView&&((TextView)v).getText().toString().contains(text))return true;
        if(v instanceof ViewGroup)for(int i=0;i<((ViewGroup)v).getChildCount();i++)
            if(textContains(((ViewGroup)v).getChildAt(i),text))return true;
        return false;
    }
    private void test()throws Exception{
        Context context=getTargetContext();
        require(Relay.all(context).isEmpty(),"fixture account storage must start empty");
        Relay a=Relay.draft(context,ENDPOINT,"A",null,false);
        a.store(new JSONObject().put("access_token","demo"),false,false);
        Relay b=Relay.draft(context,ENDPOINT,"B",null,true);
        b.store(new JSONObject().put("access_token","demo2"),false,true);
        a.select();
        Main main=(Main)startActivitySync(new Intent(context,Main.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        // Bypass only the isolated fixture setup screen; no production setup/permission step.
        ui(()->{
            Setup setup=(Setup)field(main,"setup");
            if(setup!=null){setup.close();setField(main,"setup",null);}
            method(main,"openRelay",new Class[]{Bundle.class},(Object)null);
        });
        Workbench desk=(Workbench)field(main,"desk");
        ui(()->method(main,"file",new Class[]{String.class},DIR+"small.png"));
        waitFor(()->pane(desk)!=null&&previewImage(pane(desk).body)!=null,"real image decode");
        ui(()->{
            BitmapDrawable d=(BitmapDrawable)previewImage(pane(desk).body).getDrawable();
            require(d.getBitmap().getWidth()==4&&d.getBitmap().getHeight()==3,"decoded PNG dimensions");
        });
        // Intercept the real system document picker intent and supply a test-only
        // content URI. Workbench must write original ranged bytes, not the bitmap.
        IntentFilter filter=new IntentFilter(Intent.ACTION_CREATE_DOCUMENT);
        filter.addCategory(Intent.CATEGORY_OPENABLE);
        filter.addDataType("application/octet-stream");
        Uri uri=Uri.parse("content://"+context.getPackageName()+".preview/download");
        ActivityMonitor monitor=addMonitor(filter,new ActivityResult(Activity.RESULT_OK,new Intent().setData(uri)),true);
        ui(()->{
            TextView button=download(pane(desk).bar);require(button!=null,"preview Download action");button.performClick();
        });
        File saved=new File(context.getCacheDir(),"preview-download.png");
        waitFor(()->saved.length()==73,"authorized download result");
        require(monitor.getHits()==1,"normal document picker used");
        removeMonitor(monitor);
        byte[] bytes=java.nio.file.Files.readAllBytes(saved.toPath());
        StringBuilder sha=new StringBuilder();
        for(byte value:java.security.MessageDigest.getInstance("SHA-256").digest(bytes))
            sha.append(String.format(java.util.Locale.ROOT,"%02x",value&255));
        require(sha.toString().equals("440cd5a29b925300e65e766cbb6dce63246bb8382c8654ee04327b21a0e93ac6"),"exact original PNG download");

        ui(()->method(main,"file",new Class[]{String.class},DIR+"slow.png"));
        waitFor(()->pane(desk)!=null,"slow preview started");
        final Workbench.Pane[] old={null};ui(()->old[0]=pane(desk));
        Thread.sleep(300);
        ui(()->{
            method(main,"choose",new Class[]{Relay.class},b);
            require(pane(desk)==null&&!old[0].isShowing(),"switch closes A preview");
            require(a.active(),"A remains retained and active");
        });
        Thread.sleep(2400);
        ui(()->require(previewImage(old[0].body)==null&&pane(desk)==null,"no stale image after account switch"));
        ui(()->{
            method(main,"choose",new Class[]{Relay.class},a);
            method(main,"file",new Class[]{String.class},DIR+"small.png");
        });
        waitFor(()->pane(desk)!=null&&previewImage(pane(desk).body)!=null,"reopened A preview");
        ui(()->{
            Workbench.Pane prior=pane(desk);
            method(main,"home",new Class[]{int.class},0);
            require(pane(desk)==null&&!prior.isShowing(),"page reset closes preview");
        });
        ui(()->method(main,"file",new Class[]{String.class},DIR+"wrong.png"));
        waitFor(()->pane(desk)!=null
                &&(textContains(pane(desk).body,"Unsupported or oversized image")||textContains(pane(desk).body,"图片格式不符")),
                "image MIME mismatch reported");
        ui(()->{
            require(previewImage(pane(desk).body)==null&&download(pane(desk).bar)!=null,"invalid image has no bitmap and keeps download");
            desk.pausePreview();
        });
        ui(()->method(main,"file",new Class[]{String.class},DIR+"slow.png"));
        waitFor(()->pane(desk)!=null,"background preview started");
        ui(()->require(main.moveTaskToBack(true),"move disposable activity to background"));
        waitFor(()->pane(desk)==null&&!main.isResumedForSetup(),"background closes and cancels preview");
        ui(()->main.finish());
    }
}
