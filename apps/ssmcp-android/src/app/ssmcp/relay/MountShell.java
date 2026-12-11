package app.ssmcp.relay;

import android.app.Dialog;
import android.graphics.Typeface;
import android.view.Gravity;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.widget.*;
import org.json.*;
import java.io.IOException;

/** Console for the current relay. Only an explicit Send issues a shell tool call. */
final class MountShell {
    private final Workbench desk;
    private final Main host;
    private final Relay relay;
    private final String epoch,device;
    private final Workbench.Pane view;
    private final TextView target,hint,output,send;
    private final EditText input;
    private final ScrollView scroll;
    private String interpreter="",previous="",bearer;
    private Mcp client;
    private boolean running;
    private volatile boolean closed;
    private static final int MAX_LOG=65536;

    MountShell(Workbench desk,Relay relay,String path) {
        this.desk=desk;
        this.host=desk.host;
        this.relay=relay;
        this.epoch=relay.cacheEpoch();
        String[] parts=path.split("/",4);
        device=parts.length>=3 && parts[1].equals("_hosts")?"/_hosts/"+parts[2]:"";
        view=desk.new Pane(t("MCP 终端","MCP shell"));
        LinearLayout body=view.body;
        host.put(view.bar,host.icon("menu",host.ink,t("终端选项","Console options"),this::options),
                host.dp(48),host.dp(48),0);
        LinearLayout mode=host.add(body,host.line(false));
        host.pad(mode,10,0);
        target=host.put(mode,host.trim(host.type("",15,host.blue,true)),0,host.dp(48),1);
        target.setGravity(Gravity.CENTER_VERTICAL);
        host.put(mode,host.new Symbol("down",host.blue),host.dp(25),host.dp(28),0);
        host.hit(mode,host.tint,16,this::options);
        host.space(body,10);
        hint=host.text(body,"",13,host.sub,false);
        hint.setMaxLines(3);
        scroll=host.put(body,new ScrollView(host),host.full,0,1);
        output=host.type("",14,host.ink,false);
        output.setTypeface(Typeface.MONOSPACE);
        output.setTextIsSelectable(true);
        output.setSaveEnabled(false);
        host.pad(output,4,14);
        scroll.addView(output);
        LinearLayout row=host.add(body,host.line(false));
        input=host.put(row,host.input(""),0,host.wrap,1);
        Workbench.code(input);
        input.setMaxLines(5);
        input.setMinHeight(host.dp(52));
        input.setHorizontallyScrolling(false);
        input.setImeOptions((input.getImeOptions()&~EditorInfo.IME_MASK_ACTION)|EditorInfo.IME_ACTION_NONE);
        host.space(row,8);
        send=host.put(row,host.button(t("执行","Run"),true,this::submit),host.wrap,host.dp(52),0);
        view.cleanup=()->{
            closed=true;
            previous="";
            if (!desk.io.isShutdown()) desk.io.execute(this::release);
        };
        select(Workbench.interpreter(path)?path:"");
        view.show();
    }

    private String t(String zh,String en) { return host.lang(zh,en); }

    private void select(String path) {
        interpreter=path;
        String prompt=path.isEmpty()?"MCP"+(device.isEmpty()?"":"  ·  "+device):path;
        target.setText(relay.label+"   /   "+prompt);
        target.setContentDescription(prompt);
        input.setHint(path.isEmpty()?t("输入 MCP 命令","Enter an MCP command"):t("输入设备命令","Enter a device script"));
        hint.setText(path.isEmpty()
                ?t("输入 ls /_hosts 查看设备。单独输入 /bin/bash 切换已挂载的解释器。",
                   "Use ls /_hosts to list devices. Enter /bin/bash alone to select a mounted shell.")
                :t("每次执行独立脚本，多行命令可一起运行。","Each run starts a separate script. Enter multiple lines for one run."));
    }

    private void options() {
        if (running) return;
        LinearLayout body=host.line(true);
        host.text(body,t("执行方式","Run with"),22,host.ink,true);
        host.space(body,10);
        EditText field=host.input(t("挂载的解释器路径","Mounted interpreter path"));
        field.setText(interpreter.isEmpty()?device+"/bin/bash":interpreter);
        TextView use=host.button(t("使用设备 Shell","Use device shell"),true,()->{});
        Dialog[] d={null};
        host.row(body,"terminal","MCP shell",relay.label,host.blue,()->{d[0].dismiss();select("");});
        host.space(body,8);
        host.add(body,field);
        host.space(body,8);
        host.add(body,use);
        use.setOnClickListener(v->{
            String path=field.getText().toString().trim();
            if (!MountFiles.absolute(path)) {
                field.setError(t("请输入完整的挂载路径","Enter an absolute mount path."));
                return;
            }
            d[0].dismiss();select(path);
        });
        if (!previous.isEmpty()) host.row(body,"back",t("调出上一条命令","Recall last command"),null,host.sub,()->{
            d[0].dismiss();input.setText(previous);input.setSelection(input.length());
        });
        if (output.length()>0) host.row(body,"doc",t("清空屏幕","Clear screen"),null,host.sub,()->{
            d[0].dismiss();output.setText("");previous="";
        });
        d[0]=host.sheet(body);
    }

    private void submit() {
        if (running || closed) return;
        String command=input.getText().toString();
        String value=command.trim();
        if (value.isEmpty()) return;
        if (interpreter.isEmpty() && Workbench.interpreter(value) && MountFiles.absolute(value)
                && !value.matches("(?s).*\\s.*")) {
            select(value.startsWith("/_hosts/")?value:device+value);
            input.setText("");
            return;
        }
        String mount=interpreter;
        running=true;
        previous=command;
        input.setText("");
        send.setEnabled(false);
        send.setText("…");
        append((mount.isEmpty()?"mcp":mount)+" $ "+command+"\n");
        desk.io.execute(()->{
            try {
                JSONObject result=execute(command,mount);
                String text=render(result);
                if (result.optBoolean("isError")) text=t("执行失败","Command failed")+"\n"+text;
                reply(text);
            } catch (Exception e) {
                release();
                reply(host.error(e)+"\n"+t("未自动重试，请先确认执行结果。","No retry sent. Check the result before running again."));
            }
        });
    }

    private synchronized JSONObject execute(String command,String mount) throws Exception {
        if (closed || !relay.current(epoch)) throw new Mcp.Unauthorized();
        String next=relay.grant().getString("access_token");
        if (client!=null && !next.equals(bearer)) release();
        if (client==null) {
            client=new Mcp(relay.endpoint,next);
            bearer=next;
        }
        JSONObject args=new JSONObject().put("command",command);
        if (!mount.isEmpty()) {
            JSONArray tools=client.tools();
            boolean supported=false;
            for (int i=0;i<tools.length();i++) {
                JSONObject tool=tools.getJSONObject(i);
                if (!"shell".equals(tool.optString("name"))) continue;
                JSONObject schema=tool.optJSONObject("inputSchema");
                JSONObject props=schema==null?null:schema.optJSONObject("properties");
                supported=props!=null && props.has("interpreter");
            }
            // Legacy tool schemas accept exec with a structured argument object.
            if (supported) args.put("interpreter",mount);
            else args.put("command",exec(mount,new JSONArray().put("-c").put(command)));
        }
        if (closed || !relay.current(epoch)) throw new Mcp.Unauthorized();
        return client.shell(args);
    }

    static String exec(String path,JSONArray args) throws JSONException {
        return "exec "+new JSONObject().put("path",path).put("args",new JSONObject().put("args",args));
    }

    static String render(JSONObject response) {
        JSONObject data=response.optJSONObject("structuredContent");
        if (data!=null && data.has("exitCode") && data.has("stdout")) {
            String stdout=data.optString("stdout","");
            String stderr=data.optString("stderr","");
            return stdout+(stderr.isEmpty()?"":"\n"+stderr)+"\n[exit "+data.optString("exitCode","?")+"]";
        }
        JSONArray parts=response.optJSONArray("content");
        StringBuilder out=new StringBuilder();
        if (parts!=null) for (int i=0;i<parts.length();i++) {
            JSONObject part=parts.optJSONObject(i);
            if (part!=null && "text".equals(part.optString("type"))) {
                if (out.length()>0) out.append('\n');
                out.append(part.optString("text",""));
            }
        }
        return out.length()>0 || data==null?out.toString():data.toString();
    }

    private void append(String line) {
        boolean cut=line.length()>MAX_LOG;
        if (cut) line=line.substring(0,MAX_LOG-16)+"\n…\n";
        int old=Math.max(0,Math.min(output.length(),MAX_LOG-line.length()));
        CharSequence text=output.getText();
        output.setText(text.subSequence(text.length()-old,text.length()).toString()+line);
        scroll.post(()->scroll.fullScroll(View.FOCUS_DOWN));
    }

    private void reply(String text) {
        host.runOnUiThread(()->{
            if (closed || !view.isShowing()) return;
            running=false;
            send.setEnabled(true);
            send.setText(t("执行","Run"));
            if (!relay.current(epoch)) {view.dismiss();return;}
            append(text+"\n\n");
        });
    }

    private synchronized void release() {
        if (client!=null) client.close();
        client=null;bearer=null;
    }
}
