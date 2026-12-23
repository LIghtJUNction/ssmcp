package app.ssmcp.relay;

import android.app.Dialog;
import android.widget.*;
import org.json.*;

/** Owner-provided service control. There is no fallback to a shell, sudo or an arbitrary executable. */
final class DeviceControl {
    private final Workbench desk;
    private final Main host;
    private final Relay relay;
    private final String device,mount,epoch;
    private final LinearLayout box;
    private final TextView state;
    private final Dialog dialog;

    private enum Action { STATUS, RESTART, STOP }

    DeviceControl(Workbench desk,Relay relay,String device) {
        this.desk=desk;
        this.host=desk.host;
        this.relay=relay;
        this.epoch=relay.cacheEpoch();
        this.device=device;
        this.mount=device+"/ssmcpctl";
        LinearLayout body=host.line(true);
        host.text(body,device.substring(8),23,host.ink,true);
        host.space(body,8);
        host.text(body,relay.label+"  ·  "+mount,13,host.sub,false).setTextIsSelectable(true);
        host.space(body,16);
        state=host.text(body,t("正在检查服务挂载","Checking service mount"),15,host.ink,false);
        state.setTextIsSelectable(true);
        host.space(body,12);
        box=host.add(body,host.line(true));
        dialog=host.sheet(body);
        run(null);
    }

    private String t(String zh,String en) { return host.lang(zh,en); }

    private void controls() {
        box.removeAllViews();
        host.row(box,"relay",t("查看服务状态","Service status"),null,host.blue,()->run(Action.STATUS));
        host.row(box,"refresh",t("重启 SSMCP","Restart SSMCP"),null,host.blue,()->confirm(Action.RESTART));
        host.row(box,"failed",t("停止 SSMCP","Stop SSMCP"),null,host.red,()->confirm(Action.STOP));
    }

    private void confirm(Action action) {
        String name=device.substring(8);
        LinearLayout body=host.line(true);
        host.text(body,action==Action.STOP?t("停止 SSMCP","Stop SSMCP"):t("重启 SSMCP","Restart SSMCP"),22,host.ink,true);
        host.space(body,12);
        host.text(body,action==Action.STOP?t("设备会离线，需要在设备上重新启动服务。","The device will disconnect. Start it again locally.")
                :t("该设备上的连接和传输可能中断。","Connections and transfers may be interrupted."),15,host.sub,false);
        host.space(body,16);
        host.text(body,t("输入设备名确认","Type the device name to confirm")+"  ·  "+name,14,host.ink,true);
        host.space(body,8);
        EditText entry=host.add(body,host.input(name));
        host.space(body,12);
        TextView submit=host.add(body,host.button(t("确认","Confirm"),true,()->{}));
        Dialog check=host.sheet(body);
        submit.setOnClickListener(v->{
            if (!name.contentEquals(entry.getText())) {
                entry.setError(t("设备名不匹配","Device name does not match."));
                return;
            }
            submit.setEnabled(false);
            check.dismiss();
            if (dialog.isShowing()) run(action);
        });
    }

    private void run(Action action) {
        box.removeAllViews();
        if (action!=null) state.setText(t("正在等待设备回复","Waiting for the device"));
        desk.io.execute(()->{
            try {
                if (!relay.current(epoch)) throw new Mcp.Unauthorized();
                JSONObject grant=relay.grant();
                try (Mcp m=new Mcp(relay.endpoint,grant.getString("access_token"),grant.optString(AccountIdentity.FIELD,""))) {
                    JSONArray nodes=m.list(device);
                    boolean found=false;
                    for (int i=0;i<nodes.length();i++) {
                        JSONObject n=nodes.getJSONObject(i);
                        if (mount.equals(n.optString("path")) && "file".equals(n.optString("kind"))
                                && n.optString("mode").matches("0?[15]00")) found=true;
                    }
                    if (!found) {
                        show(t("此设备未开放服务控制。请在设备上将仅接受 status、restart、stop 的专用程序挂载到 /ssmcpctl，权限设为 0500。请勿挂载通用解释器。",
                                "On the device, mount a dedicated controller at /ssmcpctl with mode 0500. It must accept only status, restart or stop. Never use a shell as the controller."),false);
                        return;
                    }
                    if (action==null) {
                        show(t("服务控制可用","Service control available"),true);
                        return;
                    }
                    if (!relay.current(epoch) || Thread.currentThread().isInterrupted()) return;
                    String verb=action.name().toLowerCase(java.util.Locale.ROOT);
                    String command=MountShell.exec(mount,new JSONArray().put(verb));
                    JSONObject result=m.shell(new JSONObject().put("command",command));
                    String text=TerminalOutput.render(result,"");
                    JSONObject data=result.optJSONObject("structuredContent");
                    if (result.optBoolean("isError") || data==null || data.optInt("exitCode",-1)!=0)
                        text=t("设备未确认操作","Device did not confirm the action")+"\n"+text;
                    else if (text.isEmpty()) text=t("已完成","Done");
                    show(text.length()>2048?text.substring(0,2048)+"…":text,true);
                }
            } catch (Exception e) {
                show(action==null?host.error(e):t("未收到确认，请刷新设备列表。不会自动重试。","No confirmation. Refresh devices. No automatic retry."),action!=null);
            }
        });
    }

    private void show(String message,boolean enabled) {
        host.runOnUiThread(()->{
            if (!dialog.isShowing() || host.isDestroyed()) return;
            if (!relay.current(epoch)) {dialog.dismiss();return;}
            state.setText(message);
            if (enabled) controls();
        });
    }
}
