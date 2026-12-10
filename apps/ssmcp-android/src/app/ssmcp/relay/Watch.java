package app.ssmcp.relay;

import android.app.*;
import android.content.*;
import android.graphics.drawable.Icon;
import android.os.*;
import android.service.notification.StatusBarNotification;
import java.util.*;
import java.util.concurrent.*;
import org.json.*;

/** An explicit, time-limited watch. No boot receiver, wake lock or persistent account data. */
public final class Watch extends Service {
    private static final String STATUS="watch", APPROVALS="approvals", STOP="app.ssmcp.relay.STOP";
    private static final int FOREGROUND=541, REQUEST=542;
    private static final long HOUR=3600000L;
    private static volatile Watch active;
    private final Handler main=new Handler(Looper.getMainLooper());
    private final ExecutorService io=Executors.newFixedThreadPool(3);
    private final Map<String,Poll> polls=new HashMap<>();
    private NotificationManager manager;
    private long until;

    private static final class Poll {
        final Set<String> seen=new HashSet<>();
        long next;
        boolean busy;
        int failures;
    }

    static boolean running(){return active!=null;}
    static void start(Context c){c.startForegroundService(new Intent(c,Watch.class));}
    static void stop(Context c){c.stopService(new Intent(c,Watch.class));}

    private static String prefix(Relay r){return "review."+r.id+".";}
    static void dismiss(Context c,Relay r,String key){
        c.getSystemService(NotificationManager.class).cancel(prefix(r)+key,REQUEST);
    }
    static void clear(Context c,Relay r){
        Watch service=active;
        if(service!=null) service.main.post(()->service.polls.remove(r.id));
        NotificationManager nm=c.getSystemService(NotificationManager.class);
        for(StatusBarNotification n:nm.getActiveNotifications()){
            if(n.getId()==REQUEST && n.getTag()!=null && n.getTag().startsWith(prefix(r)))
                nm.cancel(n.getTag(),REQUEST);
        }
    }

    @Override public IBinder onBind(Intent i){return null;}
    @Override public void onCreate(){
        super.onCreate();
        manager=getSystemService(NotificationManager.class);
        NotificationChannel ongoing=new NotificationChannel(STATUS,"监听状态",NotificationManager.IMPORTANCE_LOW);
        ongoing.setShowBadge(false);
        NotificationChannel reviews=new NotificationChannel(APPROVALS,"授权请求",NotificationManager.IMPORTANCE_HIGH);
        reviews.setLockscreenVisibility(Notification.VISIBILITY_SECRET);
        manager.createNotificationChannels(Arrays.asList(ongoing,reviews));
    }

    @Override public int onStartCommand(Intent intent,int flags,int startId){
        if(intent==null || STOP.equals(intent.getAction())){
            end();
            return START_NOT_STICKY;
        }
        if(active==this) return START_NOT_STICKY;
        PendingIntent open=PendingIntent.getActivity(this,0,
                new Intent(this,Main.class).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP|Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE);
        PendingIntent stop=PendingIntent.getService(this,0,
                new Intent(this,Watch.class).setAction(STOP),PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder status=new Notification.Builder(this,STATUS)
                .setSmallIcon(R.drawable.notify).setContentTitle("正在监听授权请求")
                .setContentText("一小时后自动停止").setContentIntent(open)
                .setWhen(System.currentTimeMillis()+HOUR).setUsesChronometer(true).setChronometerCountDown(true)
                .setOngoing(true).setCategory(Notification.CATEGORY_SERVICE)
                .addAction(new Notification.Action.Builder(Icon.createWithResource(this,R.drawable.notify),"停止",stop).build());
        if(Build.VERSION.SDK_INT>=31) status.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        try {
            startForeground(FOREGROUND,status.build());
        } catch(RuntimeException denied){
            stopSelf();
            return START_NOT_STICKY;
        }
        if(!manager.areNotificationsEnabled()){end();return START_NOT_STICKY;}
        active=this;
        until=SystemClock.elapsedRealtime()+HOUR;
        main.postDelayed(this::end,HOUR);
        tick();
        return START_NOT_STICKY;
    }

    private void tick(){
        if(active!=this) return;
        long now=SystemClock.elapsedRealtime();
        if(now>=until || !manager.areNotificationsEnabled()){end();return;}
        List<Relay> relays=Relay.all(this);
        if(relays.isEmpty()){end();return;}
        Set<String> ids=new HashSet<>();
        for(Relay relay:relays){
            ids.add(relay.id);
            Poll poll=polls.computeIfAbsent(relay.id,id->new Poll());
            if(!poll.busy && poll.next<=now){
                poll.busy=true;
                io.execute(()->fetch(relay,poll));
            }
        }
        polls.keySet().retainAll(ids);
        main.postDelayed(this::tick,4000);
    }

    private void fetch(Relay relay,Poll poll){
        if(active!=this || !relay.active()) return;
        try {
            boolean managed=Relay.managed(relay.grant());
            JSONArray requests=managed ? relay.inbox().getJSONArray("requests") : new JSONArray();
            main.post(()->{
                if(!current(relay,poll)) return;
                poll.busy=false;
                poll.failures=0;
                poll.next=SystemClock.elapsedRealtime()+(managed?20000:60000);
                Set<String> pending=new HashSet<>();
                for(int i=0;i<requests.length();i++){
                    JSONObject request=requests.optJSONObject(i);
                    if(!Review.valid(request)) continue;
                    String key=Review.key(relay,request);
                    pending.add(key);
                    if(!poll.seen.contains(key)){
                        try { notifyRequest(relay,request,key);poll.seen.add(key); }
                        catch(SecurityException revoked){end();return;}
                    }
                }
                for(String key:poll.seen) if(!pending.contains(key)) dismiss(this,relay,key);
                poll.seen.retainAll(pending);
            });
        } catch(Exception unavailable){
            main.post(()->{
                if(!current(relay,poll)) return;
                poll.busy=false;
                poll.failures=Math.min(4,poll.failures+1);
                poll.next=SystemClock.elapsedRealtime()+Math.min(300000L,20000L<<poll.failures);
            });
        }
    }
    private boolean current(Relay relay,Poll poll){
        return active==this && polls.get(relay.id)==poll && relay.active() && SystemClock.elapsedRealtime()<until;
    }

    private void notifyRequest(Relay relay,JSONObject request,String key){
        boolean tap="tap".equals(request.optString("mode"));
        long seconds=request.optLong("expires_at")-Relay.now();
        if(seconds<=0) return;
        long ttl=Math.min(3600L,seconds)*1000L;
        PendingIntent review=PendingIntent.getActivity(this,0,Review.intent(this,relay,request,false),
                PendingIntent.FLAG_IMMUTABLE);
        // Numeric approvals never expose a device name, number or request body on a notification.
        String subject=tap ? request.optString("title") : "新设备请求授权";
        String detail=tap ? request.optString("detail") : "打开后核对设备上的数字";
        Notification.Builder notification=new Notification.Builder(this,APPROVALS)
                .setSmallIcon(R.drawable.notify).setVisibility(Notification.VISIBILITY_SECRET)
                .setCategory(Notification.CATEGORY_STATUS).setLocalOnly(true)
                .setContentTitle(subject).setSubText(relay.origin).setContentText(detail)
                .setStyle(new Notification.BigTextStyle().bigText(detail))
                .setContentIntent(review).setTimeoutAfter(ttl).setOnlyAlertOnce(true);
        if(tap && subject.length()<=32 && detail.length()<=90 && detail.indexOf('\n')<0
                && Build.VERSION.SDK_INT>=31 && !Review.locked(this)){
            PendingIntent approve=PendingIntent.getActivity(this,1,Review.intent(this,relay,request,true),
                    PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_ONE_SHOT);
            notification.addAction(new Notification.Action.Builder(Icon.createWithResource(this,R.drawable.notify),
                    "批准",approve).setAuthenticationRequired(true).build());
        }
        manager.notify(prefix(relay)+key,REQUEST,notification.build());
    }

    private void end(){
        if(active==this) active=null;
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }
    @Override public void onTimeout(int startId,int fgsType){end();}
    @Override public void onDestroy(){
        if(active==this) active=null;
        main.removeCallbacksAndMessages(null);
        io.shutdownNow();
        polls.clear();
        for(StatusBarNotification n:manager.getActiveNotifications()){
            if(n.getId()==REQUEST && n.getTag()!=null && n.getTag().startsWith("review."))
                manager.cancel(n.getTag(),REQUEST);
        }
        super.onDestroy();
    }
}
