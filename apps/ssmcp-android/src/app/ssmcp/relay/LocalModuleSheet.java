package app.ssmcp.relay;

import android.app.Dialog;
import android.graphics.Typeface;
import android.text.*;
import android.view.*;
import android.widget.*;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.Callable;
import java.util.function.Consumer;
import org.json.*;

/** Local module management works even without a relay login. */
final class LocalModuleSheet {
    private final Main a;
    private final Dialog sheet;
    private final LinearLayout actions;
    private final TextView status;
    private boolean busy;
    private final static byte[] EMPTY=new byte[0];
    private String t(String zh,String en){return a.lang(zh,en);}
    LocalModuleSheet(Main a){
        this.a=a;
        LinearLayout page=a.line(true);
        a.title(page,t("本机 SSMCP","Local SSMCP"));
        a.space(page,10);
        status=a.text(page,t("Magisk / KernelSU · 请授权 Root 查询状态","Magisk / KernelSU · Grant root to check status"),15,a.sub,false);
        actions=a.add(page,a.line(true));
        row("refresh",t("授权 Root 并检查","Grant root and check"),()->control("status"));
        sheet=a.sheet(page);
    }
    private void row(String icon,String label,Runnable callback){
        a.row(actions,icon,label,null,a.sub,()->{if(!busy)callback.run();});
    }
    private <T> void work(String label,Callable<T> task,Consumer<T> done){
        if(busy || !sheet.isShowing())return;
        busy=true;status.setText(label);
        new Thread(()->{
            T value=null;
            try{value=task.call();}catch(Exception ignored){}
            final T result=value;
            a.runOnUiThread(()->{
                busy=false;
                if(!sheet.isShowing() || a.isDestroyed())return;
                if(result==null)status.setText(t("操作失败，请检查 Root 权限或配置","Operation failed. Check root access or configuration."));
                else done.accept(result);
            });
        },"Local-SSMCP").start();
    }
    private void confirm(String title,String message,Runnable run){
        new android.app.AlertDialog.Builder(a).setTitle(title).setMessage(message)
                .setNegativeButton(t("取消","Cancel"),null)
                .setPositiveButton(t("确认","Confirm"),(d,w)->{if(sheet.isShowing()&&!busy)run.run();}).show();
    }
    private void control(String op){
        work(t("正在检查服务…","Checking service…"),()->ModuleControl.run(op),result->{
            actions.removeAllViews();status.setText(result.label(a));
            row("refresh",t("刷新状态","Refresh status"),()->control("status"));
            if(!result.ready())return;
            showConnections(result.connections);
            showTraffic(result.traffic);
            if("stopped".equals(result.state)) row("power",t("启动 SSMCP","Start SSMCP"),()->control("start"));
            else{
                row("refresh",t("重启 SSMCP","Restart SSMCP"),()->confirm(t("重启服务","Restart service"),
                        t("现有远程连接将短暂断开。","Existing remote connections will briefly disconnect."),()->control("restart")));
                row("power",t("停止 SSMCP","Stop SSMCP"),()->confirm(t("停止服务","Stop service"),
                        t("远程连接将断开，直到你在本机重新启动。","Remote connections will disconnect until restarted locally."),()->control("stop")));
            }
            row("doc",t("编辑 config.toml","Edit config.toml"),this::readConfig);
            row("settings",t("插件管理","Plugin management"),()->new PluginSheet(a));
            row("shield",t("校验配置","Validate configuration"),this::validate);
            row("phone",t("一键安装并配置 Android MCP","Install and configure Android MCP"),this::askSetup);
        });
    }
    private void showConnections(LocalConnections status){
        a.space(actions,12);
        a.text(actions,t("本机连接状态","Local relay connections"),15,a.ink,true);
        if(status==null){
            a.text(actions,t("当前状态未提供可靠的逐中继连接信息。","Per-relay connection details are unavailable."),13,a.sub,false);
        }else{
            a.text(actions,status.online+"/"+status.rows.size()+" "+t("个中继已连接","relays connected"),17,a.ink,true);
            for(LocalConnections.Row row:status.rows){
                a.space(actions,5);
                a.text(actions,row.target,13,a.ink,true);
                a.text(actions,row.connected?t("已连接","Connected"):t("暂无连接 · 原因未报告","No active connection · reason not reported"),13,a.sub,false);
            }
        }
        a.text(actions,t("连接状态仅表示通道快照；登录、单次请求授权和执行结果另行确认。",
            "Connection status is a tunnel snapshot. Sign-in, individual request authorization and results are separate."),12,a.sub,false);
        a.text(actions,t("各中继独立重试。停止或重启本机服务影响全部连接。开机自启受本机模块及暂停状态影响，此处暂无状态读数。",
            "Relays reconnect independently. Stopping or restarting this local service affects all connections. Startup settings are managed locally; their status is unavailable here."),12,a.sub,false);
    }
    private void showTraffic(JSONObject traffic){
        a.space(actions,12);
        a.text(actions,t("本机中继传输有效负载","This device · relay payload"),15,a.ink,true);
        if(traffic==null){
            a.text(actions,t("流量统计暂不可用。更新模块并启动服务后开始记录。","Traffic stats unavailable. Update the module and start the service to begin measuring."),13,a.sub,false);return;
        }
        JSONObject total=traffic.optJSONObject("total"), relays=traffic.optJSONObject("relays");
        a.text(actions,traffic.optString("month")+" (UTC) · "+t("合计 ","Total ")+TrafficView.combined(total),17,a.ink,true);
        a.text(actions,TrafficView.direction(total,t("上传","Up"),t("下载","Down")),14,a.ink,false);
        java.util.Iterator<String> names=relays.keys();
        while(names.hasNext()){
            String name=names.next();JSONObject value=relays.optJSONObject(name);
            a.space(actions,5);
            a.text(actions,"(other)".equals(name)?t("其他连接","Other connections"):name,13,a.ink,true);
            a.text(actions,TrafficView.direction(value,t("上传","Up"),t("下载","Down")),13,a.sub,false);
        }
        a.space(actions,6);
        a.text(actions,t("记录始于 ","Measured since ")+TrafficView.date(traffic.optLong("first_seen"))+" UTC · "+t("最近记录 ","Last sample ")+TrafficView.date(traffic.optLong("updated_at"))+" UTC",12,a.sub,false);
        if(traffic.optLong("checkpoint_at",0)>0)a.text(actions,t("最近保存 ","Last checkpoint ")+TrafficView.date(traffic.optLong("checkpoint_at"))+" UTC",12,a.sub,false);
        if(traffic.optBoolean("stale"))a.text(actions,t("检查点较旧：可能处于空闲、服务停止或保存延迟。","Older checkpoint: idle, stopped or storage delayed."),12,a.sub,false);
        if(traffic.optBoolean("limited"))a.text(actions,t("部分连接合并显示或记录范围受限。","Some connections are grouped or history is limited."),12,a.sub,false);
        a.text(actions,t("UTC自然月；仅本机模块发布端中继二进制负载（压缩后）；包括请求/响应及重传。每5秒尝试保存，正常停止时补存。异常退出或存储失败时可能漏记。运营商流量、TLS/WS控制、握手、直连局域网和账号配额另计。",
            "UTC calendar month; this module publisher's relay binary payload after compression, including requests, responses and retries. Attempts checkpoints every 5 seconds and flushes on normal stop. Abrupt exits or storage failures may lose recent samples. Carrier data, TLS/WS control, handshake, direct LAN and account quota are separate."),12,a.sub,false);
        a.space(actions,12);
    }
    private void validate(){
        work(t("正在校验…","Validating…"),()->ModuleControl.config("validate",EMPTY),r->
            status.setText(r.ok()?t("配置校验通过（含 config.d）","Configuration valid (including config.d)"):
                    t("配置校验失败，请检查主文件及 config.d","Configuration invalid. Check the main file and config.d.")));
    }
    private void readConfig(){
        work(t("正在读取配置…","Reading configuration…"),()->{
            ModuleControl.Raw r=ModuleControl.config("read",EMPTY);
            if(!r.ok())throw new java.io.IOException();
            Object v=new JSONTokener(r.output).nextValue();
            if(!(v instanceof String))throw new java.io.IOException();
            return (String)v;
        },this::editor);
    }
    private void editor(String original){
        status.setText(t("已读取本机配置","Local configuration loaded"));
        LinearLayout page=a.line(true);
        a.title(page,"config.toml");
        a.text(page,t("主文件 · 保存时校验所有 config.d 片段。连接设置更改后请手动重启。",
                "Main file · All config.d fragments are validated on save. Restart manually after changing connection settings."),14,a.sub,false);
        EditText input=a.add(page,new EditText(a));
        input.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_MULTI_LINE|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        input.setTextColor(a.ink);input.setTypeface(Typeface.MONOSPACE);input.setTextSize(13);
        input.setGravity(Gravity.TOP|Gravity.START);input.setMinLines(10);input.setMaxLines(18);
        input.setSaveEnabled(false);input.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
        input.setBackground(a.box(a.soft,12));a.pad(input,12,12);
        input.setText(original);
        TextView feedback=a.text(page,"",14,a.sub,false);
        Dialog editor=a.sheet(page);
        editor.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        a.add(page,a.button(t("校验并保存","Validate and save"),true,()->{
            if(busy)return;
            String next=input.getText().toString();
            if(next.getBytes(StandardCharsets.UTF_8).length>1024*1024){
                feedback.setText(t("文件超过 1 MiB","File exceeds 1 MiB"));return;
            }
            if(next.equals(original)){editor.dismiss();status.setText(t("配置未修改","No changes"));return;}
            input.setEnabled(false);
            work(t("正在校验并保存…","Validating and saving…"),()->{
                try {
                    byte[] request=new JSONObject().put("original",original).put("contents",next).toString().getBytes(StandardCharsets.UTF_8);
                    return ModuleControl.config("save",request);
                }catch(Exception e){return new ModuleControl.Raw(-1,"error");}
            },r->{
                if(r.ok()){
                    editor.dismiss();status.setText(t("配置已保存。需要时重启服务。","Saved. Restart the service if needed."));
                }else{
                    input.setEnabled(true);
                    feedback.setText(t("保存失败：配置无效、已被另一进程修改或权限不足。原文件保留，请检查或重新打开编辑器。",
                            "Not saved: invalid configuration, concurrent modification or insufficient permission. Original kept; check or reload the editor."));
                    status.setText(t("未保存配置","Configuration not saved"));
                }
            });
        }));
        a.add(page,a.button(t("关闭","Close"),false,editor::dismiss));
    }
    private void askSetup(){
        confirm(t("安装并共享 Android MCP","Install and share Android MCP"),
                t("仅安装官方签名版本（缺失或过旧时），保留已有配置；新建 /android 资源将共享给已获授权的中继账户。Android MCP 内的插件、接管及人类授权仍需按手机端设置执行。",
                  "Install only the signed official version if missing or outdated, preserving existing settings. A new /android resource is shared with authorized relay accounts. Android MCP's plugin, takeover and consent rules still apply."),
                ()->work(t("正在安装并配置…","Installing and configuring…"),()->AndroidMcpSetup.setup(a),this::showSetup));
    }
    private void showSetup(String result){
        switch(result){
            case "configured":status.setText(t("已安装并创建 /android · 本地 HTTP 服务已就绪","Installed and configured /android · Local HTTP service ready"));break;
            case "managed_ready":status.setText(t("本地 HTTP 服务已就绪 · 配置不变","Managed HTTP service ready · Configuration unchanged"));break;
            case "existing_http":status.setText(t("已安装 · 保留现有 HTTP /android 配置（未重启服务）","Installed · Existing HTTP /android kept (service not restarted)"));break;
            case "conflict":status.setText(t("已有同名资源或挂载冲突，未覆盖","Resource or mount conflict. Nothing overwritten."));break;
            case "signer":case "integrity":status.setText(t("APK 签名或校验失败，已停止","APK signature or integrity check failed. Stopped."));break;
            case "legacy_update":status.setText(t("现有 HTTP 服务需单独更新 Android MCP，未重启","Update the existing HTTP service separately. Not restarted."));break;
            case "port_in_use":status.setText(t("本地 17843 端口已使用，未创建第二个服务","Local port 17843 is in use. No second service configured."));break;
            case "unsupported":status.setText(t("需 Android 12+ 主用户及 Root 模式","Android 12+ primary user and root required"));break;
            case "service_start":status.setText(t("Android MCP 本地服务启动或验证失败，请重试","Local Android MCP startup or verification failed. Retry."));break;
            case "shell":status.setText(t("无法以 Android shell 身份启动，请检查 Root 实现","Cannot launch as Android shell. Check the root implementation."));break;
            default:status.setText(t("配置未完成，请检查网络、权限和配置后重试","Setup incomplete. Check network, permissions and configuration, then retry."));
        }
    }
}
