package app.ssmcp.relay;

import android.app.*;
import android.content.*;
import android.content.pm.PackageInstaller;

public final class UpdateResult extends BroadcastReceiver {
    static final int NOTICE = 1903;
    static volatile Intent confirmation;
    @Override public void onReceive(Context c, Intent i) {
        SharedPreferences p = Updates.prefs(c);
        int id = i.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1);
        if (id < 0 || p.getInt("session", -1) != id) return;
        NotificationManager notices = c.getSystemService(NotificationManager.class);
        int status = i.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent confirm = i.getParcelableExtra(Intent.EXTRA_INTENT);
            if (confirm != null) {
                confirmation = confirm;
                p.edit().putString(Updates.STATUS, UpdateStatus.PENDING).apply();
                if (UpdateSheet.showConfirmation()) return;
                String channel = "app-updates";
                notices.createNotificationChannel(new NotificationChannel(channel, Words.get(c, "应用更新", "App updates"),
                        NotificationManager.IMPORTANCE_DEFAULT));
                if (notices.areNotificationsEnabled()) {
                    PendingIntent open = PendingIntent.getActivity(c, id, confirm, PendingIntent.FLAG_IMMUTABLE);
                    notices.notify(NOTICE, new Notification.Builder(c, channel)
                            .setSmallIcon(android.R.drawable.stat_sys_download_done)
                            .setContentTitle(Words.get(c, "SSMCP 更新已就绪", "SSMCP update ready"))
                            .setContentText(Words.get(c, "点按确认安装", "Tap to confirm installation"))
                            .setContentIntent(open).setAutoCancel(true).build());
                }
                return;
            }
        }
        confirmation = null;
        notices.cancel(NOTICE);
        p.edit().remove("session").putString(Updates.STATUS,
                status == PackageInstaller.STATUS_SUCCESS ? UpdateStatus.SUCCESS : UpdateStatus.FAILURE).apply();
    }
}
