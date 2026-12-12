package app.ssmcp.relay;

import android.app.*;
import android.content.*;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;
import android.view.View;
import android.widget.*;
import java.lang.ref.WeakReference;
import java.text.DateFormat;
import java.util.Date;

final class UpdateSheet implements SharedPreferences.OnSharedPreferenceChangeListener {
    private static WeakReference<UpdateSheet> active = new WeakReference<>(null);
    private final Main host;
    private final SharedPreferences prefs;
    private final long installed;
    private final TextView status, install, check;
    private final Dialog dialog;
    private final Switch toggle;
    private boolean busy, awaitingAuto;
    private long awaitingInstall;

    UpdateSheet(Main host) {
        this.host = host;
        prefs = Updates.prefs(host);
        android.content.pm.PackageInfo info = Updates.installed(host);
        installed = info.getLongVersionCode();
        LinearLayout page = host.line(true);
        host.title(page, host.lang("应用更新","App updates"));
        host.space(page, 10);
        host.text(page, "SSMCP  " + info.versionName, 16, host.ink, true);
        status = host.text(page, "", 14, host.sub, false);
        status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        host.space(page, 22);
        toggle = host.add(page, new Switch(host));
        toggle.setText(host.lang("自动更新","Automatic updates"));
        toggle.setTextSize(16);
        toggle.setTextColor(host.ink);
        toggle.setMinHeight(host.dp(48));
        toggle.setChecked(Updates.enabled(host));
        host.text(page, host.lang("每天在非计费网络检查并安装 GitHub 正式版。系统可能要求确认。","Check GitHub daily on unmetered networks. Android may ask before installing."), 14, host.sub, false);
        toggle.setOnCheckedChangeListener((v, on) -> {
            if (on && !permission()) {
                awaitingAuto = true;
                toggle.setChecked(false);
                return;
            }
            if (!UpdateJob.schedule(host, on)) {
                toggle.setChecked(false);
                host.note(host.lang("系统暂时无法安排自动更新","Could not schedule updates"));
                return;
            }
            if (on) notifications();
        });
        host.space(page, 24);
        install = host.add(page, host.button(host.lang("安装更新","Install update"), true, () -> {
            if (showConfirmation()) return;
            long code = prefs.getLong("latest", 0);
            if (permission()) run(code);
            else awaitingInstall = code;
        }));
        check = host.add(page, host.button(host.lang("检查更新","Check for updates"), false, () -> run(0)));
        dialog = host.sheet(page);
        active = new WeakReference<>(this);
        prefs.registerOnSharedPreferenceChangeListener(this);
        dialog.setOnDismissListener(d -> {
            prefs.unregisterOnSharedPreferenceChangeListener(this);
            if (active.get() == this) active.clear();
        });
        render();
    }

    static void resumed(Main host) {
        UpdateSheet sheet = active.get();
        if (sheet == null || sheet.host != host) return;
        boolean enable = sheet.awaitingAuto;
        long code = sheet.awaitingInstall;
        sheet.awaitingAuto = false;
        sheet.awaitingInstall = 0;
        if (host.getPackageManager().canRequestPackageInstalls()) {
            if (enable) sheet.toggle.setChecked(true);
            if (code != 0) sheet.run(code);
        }
    }

    private void notifications() {
        if (Build.VERSION.SDK_INT >= 33 &&
                host.checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) != 0)
            host.requestPermissions(new String[]{android.Manifest.permission.POST_NOTIFICATIONS}, 510);
    }

    private boolean permission() {
        if (host.getPackageManager().canRequestPackageInstalls()) return true;
        host.note(host.lang("请允许 SSMCP 安装应用","Allow SSMCP to install updates"));
        try {
            host.startActivity(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.parse("package:" + host.getPackageName())));
        } catch (ActivityNotFoundException e) {
            host.note(host.lang("请在系统设置中允许安装未知应用","Allow installation in Android settings"));
        }
        return false;
    }

    static boolean showConfirmation() {
        UpdateSheet sheet = active.get();
        Intent intent = UpdateResult.confirmation;
        if (sheet == null || !sheet.dialog.isShowing() || !sheet.dialog.getWindow().getDecorView().hasWindowFocus()
                || intent == null) return false;
        try {
            sheet.host.startActivity(intent);
            sheet.host.getSystemService(NotificationManager.class).cancel(UpdateResult.NOTICE);
            return true;
        } catch (ActivityNotFoundException e) {
            UpdateResult.confirmation = null;
            return false;
        }
    }

    private void run(long selected) {
        if (busy) return;
        busy = true;
        render();
        status.setText(selected == 0 ? host.lang("正在检查版本","Checking version") : host.lang("正在下载并校验安装包","Downloading and verifying"));
        Context app = host.getApplicationContext();
        new Thread(() -> {
            Updates.check(app, selected, false);
            host.runOnUiThread(() -> {
                busy = false;
                if (dialog.isShowing()) render();
            });
        }, "SSMCP-check-update").start();
    }
    @Override public void onSharedPreferenceChanged(SharedPreferences p, String key) { render(); }
    private void render() {
        check.setEnabled(!busy);
        install.setEnabled(!busy);
        if (busy) return;
        long latest = prefs.getLong("latest", 0);
        boolean newer = latest > installed;
        boolean canContinue = newer && UpdateResult.confirmation != null;
        String saved = prefs.getString(Updates.STATUS, host.lang("从 GitHub 获取正式版本","Official releases on GitHub"));
        String state = UpdateStatus.display(saved, Words.english(host), canContinue);
        if (prefs.getLong("base", installed) < installed && latest == installed) state = host.lang("已更新到当前版本","Updated");
        long time = prefs.getLong("checked", 0);
        if (time > 0) state += host.lang("\n上次检查  ","\nLast checked  ") + DateFormat.getDateTimeInstance(
                DateFormat.SHORT, DateFormat.SHORT).format(new Date(time));
        status.setText(state);
        install.setVisibility(newer ? View.VISIBLE : View.GONE);
        install.setText(canContinue ? host.lang("继续安装","Continue installation") : host.lang("安装 ","Install ") + prefs.getString("name", ""));
    }
}
