package app.ssmcp.relay;

import android.app.*;
import android.app.job.*;
import android.content.*;
import android.content.pm.PackageManager;
import android.graphics.drawable.Icon;
import android.os.*;
import android.service.notification.StatusBarNotification;
import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicInteger;
import org.json.*;

/** Foreground inbox reads and finite, system-scheduled checks share one notification queue. */
public final class Watch extends JobService {
    private static final String APPROVALS="approvals", ENABLED="enabled";
    private static final int PERIODIC=0x53534e, INITIAL=0x53534f, REQUEST=542;
    private static final AtomicInteger generation=new AtomicInteger();
    // Serialize publication and cancellation without doing notification IPC on the UI thread.
    private static final ExecutorService changes=new ThreadPoolExecutor(0,1,15,TimeUnit.SECONDS,
            new LinkedBlockingQueue<>(),r->new Thread(r,"SSMCP-notifications"));
    private final Map<Integer,Thread> tasks=new HashMap<>();
    private final Handler main=new Handler(Looper.getMainLooper());

    private static SharedPreferences prefs(Context c){return c.getSharedPreferences("approval-alerts",0);}
    static boolean enabled(Context c){return prefs(c).getBoolean(ENABLED,false);}
    static boolean allowed(Context c){
        if(Build.VERSION.SDK_INT>=33 && c.checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS)
                !=PackageManager.PERMISSION_GRANTED)return false;
        NotificationManager nm=c.getSystemService(NotificationManager.class);
        NotificationChannel channel=nm.getNotificationChannel(APPROVALS);
        return nm.areNotificationsEnabled() && (channel==null || channel.getImportance()!=NotificationManager.IMPORTANCE_NONE);
    }
    static void migrate(Context context){
        Context c=context.getApplicationContext();
        changes.execute(()->{
            NotificationManager nm=c.getSystemService(NotificationManager.class);
            if(nm.getNotificationChannel("watch")!=null){
                nm.cancel(541);
                nm.deleteNotificationChannel("watch");
                if(!enabled(c))cancelReviews(c,"review.");
            }
            // The former one-hour session and an OS permission are not an opt-in.
            if(enabled(c) && allowed(c) && c.getSystemService(JobScheduler.class).getPendingJob(PERIODIC)==null){
                try{schedule(c,false);}
                catch(IllegalStateException | SecurityException unavailable){ /* Retry on the next launch. */ }
            }
        });
    }
    private static synchronized boolean schedule(Context c,boolean initial){
        if(!initial && !enabled(c))return false;
        NotificationChannel channel=new NotificationChannel(APPROVALS,Words.get(c,"授权请求","Approval request"),NotificationManager.IMPORTANCE_HIGH);
        channel.setLockscreenVisibility(Notification.VISIBILITY_SECRET);
        c.getSystemService(NotificationManager.class).createNotificationChannel(channel);
        if(!allowed(c))return false;
        JobScheduler jobs=c.getSystemService(JobScheduler.class);
        ComponentName service=new ComponentName(c,Watch.class);
        JobInfo periodic=new JobInfo.Builder(PERIODIC,service)
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setPeriodic(TimeUnit.MINUTES.toMillis(15),TimeUnit.MINUTES.toMillis(5))
                .setPersisted(true).build();
        if(jobs.schedule(periodic)!=JobScheduler.RESULT_SUCCESS)return false;
        prefs(c).edit().putBoolean(ENABLED,true).apply();
        if(initial)jobs.schedule(new JobInfo.Builder(INITIAL,service)
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY).build());
        return true;
    }
    static boolean start(Context c){
        try{return schedule(c,true);}
        catch(IllegalStateException | SecurityException failure){stop(c);return false;}
    }
    static synchronized void stop(Context context){
        Context c=context.getApplicationContext();
        generation.incrementAndGet();
        prefs(c).edit().clear().apply();
        JobScheduler jobs=c.getSystemService(JobScheduler.class);
        jobs.cancel(PERIODIC);
        jobs.cancel(INITIAL);
        changes.execute(()->cancelReviews(c,"review."));
    }
    private static String prefix(Relay r){return "review."+r.id+".";}
    static void dismiss(Context c,Relay r,String key){
        NotificationManager manager=c.getSystemService(NotificationManager.class);
        changes.execute(()->manager.cancel(prefix(r)+key,REQUEST));
    }
    private static void cancelReviews(Context c,String prefix){
        NotificationManager nm=c.getSystemService(NotificationManager.class);
        for(StatusBarNotification n:nm.getActiveNotifications()){
            if(n.getId()==REQUEST && n.getTag()!=null && n.getTag().startsWith(prefix))nm.cancel(n.getTag(),REQUEST);
        }
    }
    static void clear(Context context,Relay r){
        Context c=context.getApplicationContext();
        changes.execute(()->{
            prefs(c).edit().remove(prefix(r)).apply();
            cancelReviews(c,prefix(r));
        });
    }

    @Override public boolean onStartJob(JobParameters params){
        if(!Setup.configured(this))return false;
        if(!enabled(this) || !allowed(this))return false;
        Context c=getApplicationContext();
        int ticket=generation.get();
        Thread work=new Thread(()->{
            Thread self=Thread.currentThread();
            try{
                for(Relay r:Relay.all(c)){
                    if(self.isInterrupted() || ticket!=generation.get() || !enabled(c) || !allowed(c))break;
                    String epoch=r.cacheEpoch();
                    try{
                        if(!r.current(epoch))continue;
                        JSONArray requests=Relay.managed(r.grant())?r.inbox().getJSONArray("requests"):new JSONArray();
                        if(!self.isInterrupted())enqueue(c,r,epoch,requests,ticket,self);
                    }catch(Exception offline){ /* A transient failure is not an empty inbox. */ }
                }
            }finally{
                // Keep the job alive until all its notification writes have finished.
                changes.execute(()->main.post(()->{
                    if(tasks.remove(params.getJobId(),self))jobFinished(params,false);
                }));
            }
        },"SSMCP-approval-check");
        tasks.put(params.getJobId(),work);
        work.start();
        return true;
    }
    @Override public boolean onStopJob(JobParameters params){
        Thread task=tasks.remove(params.getJobId());
        if(task!=null)task.interrupt();
        return false;
    }
    static void reconcile(Context context,Relay r,String epoch,JSONArray requests){
        if(requests!=null && enabled(context))enqueue(context.getApplicationContext(),r,epoch,requests,generation.get(),null);
    }
    private static void enqueue(Context c,Relay r,String epoch,JSONArray requests,int ticket,Thread job){
        changes.execute(()->{
            if(ticket!=generation.get() || (job!=null && job.isInterrupted()) || !r.current(epoch)
                    || !enabled(c) || !allowed(c))return;
            SharedPreferences p=prefs(c);
            Set<String> seen=p.getStringSet(prefix(r),Collections.emptySet());
            Set<String> pending=new HashSet<>();
            NotificationManager nm=c.getSystemService(NotificationManager.class);
            for(int i=0;i<requests.length();i++){
                JSONObject q=requests.optJSONObject(i);
                if(!Review.valid(q))continue;
                String key=Review.key(r,q);
                if(!pending.add(key) || seen.contains(key))continue;
                if(ticket!=generation.get() || !r.current(epoch) || (job!=null && job.isInterrupted()))return;
                try{notifyRequest(c,nm,r,q,key);}
                catch(SecurityException revoked){return;}
            }
            for(String old:seen)if(!pending.contains(old))nm.cancel(prefix(r)+old,REQUEST);
            // Keep only request fingerprints. Swiping away an alert must not cause repeats.
            if(!pending.equals(seen) && ticket==generation.get() && r.current(epoch))
                p.edit().putStringSet(prefix(r),pending).apply();
        });
    }

    private static void notifyRequest(Context c,NotificationManager manager,Relay relay,JSONObject request,String key){
        boolean tap="tap".equals(request.optString("mode"));
        long seconds=request.optLong("expires_at")-Relay.now();
        if(seconds<=0)return;
        long ttl=Math.min(3600L,seconds)*1000L;
        PendingIntent review=PendingIntent.getActivity(c,0,Review.intent(c,relay,request,key,false),
                PendingIntent.FLAG_IMMUTABLE);
        // Numeric approvals never expose a device name, number or request body on a notification.
        String subject=tap ? request.optString("title") : Words.get(c,"新设备请求授权","New device request");
        String detail=tap ? request.optString("detail") : Words.get(c,"打开后核对设备上的数字","Open to check the number on your device");
        Notification.Builder notification=new Notification.Builder(c,APPROVALS)
                .setSmallIcon(R.drawable.mark).setVisibility(Notification.VISIBILITY_SECRET)
                .setCategory(Notification.CATEGORY_STATUS).setLocalOnly(true)
                .setContentTitle(subject).setSubText(relay.origin).setContentText(detail)
                .setStyle(new Notification.BigTextStyle().bigText(detail))
                .setContentIntent(review).setTimeoutAfter(ttl).setOnlyAlertOnce(true);
        if(!AppLock.enabled(c) && tap && subject.length()<=32 && detail.length()<=90 && detail.indexOf('\n')<0
                && Build.VERSION.SDK_INT>=31 && !Review.locked(c)){
            PendingIntent approve=PendingIntent.getActivity(c,1,Review.intent(c,relay,request,key,true),
                    PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_ONE_SHOT);
            notification.addAction(new Notification.Action.Builder(Icon.createWithResource(c,R.drawable.mark),
                    Words.get(c,"批准","Approve"),approve).setAuthenticationRequired(true).build());
        }
        manager.notify(prefix(relay)+key,REQUEST,notification.build());
    }
}
