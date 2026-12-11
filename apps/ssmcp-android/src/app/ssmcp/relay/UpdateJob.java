package app.ssmcp.relay;

import android.app.job.*;
import android.content.*;
import java.util.concurrent.TimeUnit;

public final class UpdateJob extends JobService {
    private static final int ID = 0x53534d;
    private Thread task;

    static boolean schedule(Context c, boolean on) {
        JobScheduler scheduler = c.getSystemService(JobScheduler.class);
        if (!on) {
            Updates.prefs(c).edit().putBoolean(Updates.AUTO, false).apply();
            scheduler.cancel(ID);
            return true;
        }
        JobInfo job = new JobInfo.Builder(ID, new ComponentName(c, UpdateJob.class))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_UNMETERED)
                .setPeriodic(TimeUnit.HOURS.toMillis(24))
                .setPersisted(true).build();
        boolean ok = scheduler.schedule(job) == JobScheduler.RESULT_SUCCESS;
        Updates.prefs(c).edit().putBoolean(Updates.AUTO, ok).apply();
        return ok;
    }
    @Override public boolean onStartJob(JobParameters params) {
        if (!Updates.enabled(this)) return false;
        task = new Thread(() -> {
            Updates.check(getApplicationContext(), 0, true);
            if (!Thread.currentThread().isInterrupted()) jobFinished(params, false);
        }, "SSMCP-app-update");
        task.start();
        return true;
    }
    @Override public boolean onStopJob(JobParameters params) {
        if (task != null) task.interrupt();
        return Updates.enabled(this);
    }
}
