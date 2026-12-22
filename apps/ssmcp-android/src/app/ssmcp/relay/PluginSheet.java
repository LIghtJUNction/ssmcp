package app.ssmcp.relay;

import android.app.Dialog;
import android.graphics.Typeface;
import android.text.InputType;
import android.view.*;
import android.widget.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.concurrent.Callable;
import java.util.function.Consumer;
import org.json.*;

/** Local-only plugin management. A configured mount is not a running upstream. */
final class PluginSheet {
    private final Main a;
    private final Dialog sheet;
    private final LinearLayout rows;
    private final TextView status;
    private boolean busy;
    private static final byte[] EMPTY=new byte[0];
    private final HashSet<String> registry=new HashSet<>();
    private String t(String zh,String en){return a.lang(zh,en);}
    PluginSheet(Main host){
        a=host;
        LinearLayout page=a.line(true);
        a.title(page,t("本机插件","Local plugins"));
        a.text(page,t("插件配置保存在 config.d；不会自动安装上游程序，运行状态未检测。",
                "Configuration is managed in config.d. Upstream programs are not installed automatically; runtime status is not checked."),14,a.sub,false);
        a.space(page,12);
        status=a.text(page,"",14,a.sub,false);
        status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        rows=a.add(page,a.line(true));
        boolean root=Setup.rootMode(a);
        if(root){
            a.row(page,"refresh",t("检查本机插件","Check local plugins"),t("需要新版模块 CLI 和 Root 授权","Requires a newer module CLI and root authorization"),a.sub,this::reload);
            a.row(page,"doc",t("导入清单 JSON","Import manifest JSON"),t("本地粘贴已审核的清单；安装默认禁用","Paste a reviewed local manifest; install disabled"),a.sub,this::importManifest);
        }else{
            a.text(page,t("普通模式仅共享扩展内的允许目录，不支持执行插件。若需管理 Root 发布端插件，请先切换运行方式并授权模块。",
                    "Standard mode only shares allowed extension directories and cannot run plugins. Switch to Root mode and authorize the module to manage Root publisher plugins."),15,a.ink,false);
        }
        a.row(page,"doc",t("插件规范与官方预设","Plugin specification and presets"),
                "github.com/LIghtJUNction/ssmcp",a.blue,()->{
                    if(a.gate.blocked())return;
                    try{a.startActivity(new android.content.Intent(android.content.Intent.ACTION_VIEW,
                            android.net.Uri.parse("https://github.com/LIghtJUNction/ssmcp/blob/main/docs/plugins.zh-CN.md")));}
                    catch(Exception e){a.note(t("找不到浏览器","No browser available"));}
                });
        sheet=a.sheet(page);
        sheet.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
    }
    private boolean active(){return sheet.isShowing()&&!a.isDestroyed()&&!a.isFinishing()&&!a.gate.blocked()&&Setup.rootMode(a);}
    private <T> void work(String message,Callable<T> task,Consumer<T> done){
        if(busy||!active())return;
        busy=true;status.setText(message);
        new Thread(()->{
            T value=null;try{value=task.call();}catch(Exception ignored){}
            final T result=value;
            a.runOnUiThread(()->{
                busy=false;
                if(!active())return;
                if(result==null){status.setText(t("操作失败。请检查新版模块、Root 权限及配置。","Operation failed. Check the newer module, root access and configuration."));return;}
                done.accept(result);
            });
        },"Local-plugin").start();
    }
    private static ModuleControl.Raw call(String op,String id,byte[] body){return ModuleControl.plugin(op,id,body);}
    private static JSONObject object(ModuleControl.Raw r) throws JSONException,java.io.IOException{
        if(!r.ok())throw new java.io.IOException();
        return new JSONObject(r.output);
    }
    private static final class Catalog {
        final JSONArray local,official;
        Catalog(JSONArray l,JSONArray o){local=l;official=o;}
    }
    private void reload(){
        work(t("读取插件配置…","Reading plugin configuration…"),()->new Catalog(
                object(call("list","",EMPTY)).getJSONArray("plugins"),
                object(call("search","",EMPTY)).getJSONArray("plugins")),this::render);
    }
    private void render(Catalog catalog){
        rows.removeAllViews();registry.clear();
        for(int n=0;n<catalog.official.length();n++){
            JSONObject v=catalog.official.optJSONObject(n);
            if(v!=null&&PluginCommand.id(v.optString("id")))registry.add(v.optString("id"));
        }
        HashSet<String> installed=new HashSet<>();
        a.section(rows,t("已安装配置","Installed configurations"));
        for(int n=0;n<catalog.local.length();n++){
            JSONObject v=catalog.local.optJSONObject(n);
            if(v==null)continue;
            String id=v.optString("id");
            if(!PluginCommand.id(id))continue;
            installed.add(id);
            boolean enabled=v.optBoolean("enabled");
            String label=v.optString("name",id)+" · "+v.optString("version");
            a.row(rows,enabled?"yes":"doc",label,id+" · "+(enabled?t("配置启用","Config enabled"):t("配置禁用","Config disabled")),a.sub,
                    ()->detail(id,true,enabled));
        }
        if(installed.isEmpty())a.text(rows,t("暂无已安装插件","No installed plugins"),14,a.sub,false);
        a.section(rows,t("内置官方注册表","Bundled official registry"));
        for(int n=0;n<catalog.official.length();n++){
            JSONObject v=catalog.official.optJSONObject(n);if(v==null)continue;
            String id=v.optString("id");if(!PluginCommand.id(id))continue;
            if(installed.contains(id))continue;
            a.row(rows,"doc",v.optString("name",id)+" · "+v.optString("version"),id+" · "+t("未安装","Not installed"),a.blue,
                    ()->detail(id,false,false));
        }
        status.setText(t("已读取本机配置；未探测上游程序是否就绪。","Local configuration loaded; upstream runtime readiness not checked."));
    }
    private static final class Manifest {
        final String id,version,config,name,description;
        final byte[] raw;
        Manifest(String text) throws Exception {
            JSONObject data=new JSONObject(text);
            id=data.getString("id");version=data.getString("version");
            config=data.getString("config");name=data.getString("name");description=data.getString("description");
            if(!PluginCommand.id(id))throw new java.io.IOException();
            raw=text.getBytes(StandardCharsets.UTF_8);
            if(raw.length>PluginCommand.LIMIT||raw.length==0)throw new java.io.IOException();
        }
    }
    private Manifest read(String mode,String id,byte[] manifest) throws Exception {
        ModuleControl.Raw r=call(mode,id,manifest);
        if(!r.ok())throw new java.io.IOException();
        Manifest value=new Manifest(r.output);
        if(!id.isEmpty()&&!id.equals(value.id))throw new java.io.IOException();
        return value;
    }
    private void detail(String id,boolean installed,boolean enabled){
        work(t("读取清单…","Reading manifest…"),()->read(installed?"inspect":"registry",id,EMPTY),m->showDetails(m,installed,enabled));
    }
    private void explain(LinearLayout p,Manifest m){
        a.text(p,m.id+" · "+m.version,15,a.sub,true).setTextIsSelectable(true);
        a.text(p,m.description,14,a.sub,false).setTextIsSelectable(true);
        a.space(p,10);
        a.text(p,t("实际声明 · 命令、参数、资源和挂载","Exact declarations · commands, arguments, resources and mounts"),13,a.ink,true);
        TextView code=a.text(p,m.config,13,a.ink,false);
        code.setTypeface(Typeface.MONOSPACE);code.setTextIsSelectable(true);code.setBackground(a.box(a.soft,10));a.pad(code,12,12);
        a.space(p,10);
        a.text(p,t("启用后现有发布进程可能重载；stdio 程序继承发布账号权限与环境（可能为 Root），不是沙箱。仅启用可信并已独立安装的本机程序。不会自动启动或安装 p2mcp / Desktop Commander 以检测运行状态。",
                   "Enabling can reload an active publisher. Stdio programs inherit the publisher's OS permissions and environment (possibly root); this is not a sandbox. Enable only trusted, separately installed programs. No automatic installation or launch of p2mcp / Desktop Commander to test readiness."),14,a.sub,false);
    }
    private void button(LinearLayout p,String label,boolean primary,Runnable action){
        a.space(p,8);a.add(p,a.button(label,primary,action));
    }
    private void confirm(String title,String text,Runnable action){
        if(!active()||busy)return;
        android.app.AlertDialog d=new android.app.AlertDialog.Builder(a).setTitle(title).setMessage(text)
                .setNegativeButton(t("取消","Cancel"),null)
                .setPositiveButton(t("确认","Confirm"),(dialog,w)->{if(active()&&!busy)action.run();}).create();
        d.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        d.show();
    }
    private void mutate(String op,String id,byte[] raw){
        work(t("正在修改配置…","Changing configuration…"),()->call(op,id,raw),r->{
            if(!r.ok()){
                status.setText(r.code==47?t("清单在审核后已变化，请重新查看。","Manifest changed after review. Inspect it again."):
                        t("修改失败；检查冲突、Root 权限、模块及 config.d。","Change failed; check conflicts, root access, module and config.d."));
                return;
            }
            // Never infer that an enabled process is online from a config receipt.
            reload();
        });
    }
    private void showDetails(Manifest m,boolean installed,boolean enabled){
        if(!active())return;
        LinearLayout p=a.line(true);a.title(p,m.name);explain(p,m);
        Dialog d=a.sheet(p);d.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        if(!installed)button(p,t("安装配置（禁用）","Install configuration (disabled)"),true,()->{
            if(!d.isShowing()||!active())return;
            confirm(t("安装禁用配置","Install disabled configuration"),t("只写入受管配置，不安装上游程序，也不启用。","Only a managed configuration is written; no upstream installation or activation."),()->{d.dismiss();mutate("install","",m.raw);});
        });
        else {
            button(p,enabled?t("禁用配置","Disable configuration"):t("启用已审核配置","Enable reviewed configuration"),true,()->{
                if(!d.isShowing()||!active())return;
                confirm(enabled?t("禁用插件","Disable plugin"):t("启用插件","Enable plugin"),
                        enabled?t("禁用该受管片段，不卸载程序。","Disable this managed fragment; does not uninstall the program."):
                                t("确认以上完整命令、资源和挂载。程序可继承 Root 发布进程权限及环境。","Confirm the full commands, resources and mounts above. Programs may inherit root publisher permissions and environment."),
                        ()->{d.dismiss();mutate(enabled?"disable":"enable",m.id,enabled?EMPTY:m.raw);});
            });
            if(registry.contains(m.id))button(p,t("预览官方更新","Preview official update"),false,()->{
                if(!d.isShowing()||!active())return;
                work(t("读取候选清单…","Reading candidate manifest…"),()->read("registry",m.id,EMPTY),next->{
                    d.dismiss();showUpdate(m,next);
                });
            });
            button(p,t("移除受管配置","Remove managed configuration"),false,()->{
                if(!d.isShowing()||!active())return;
                confirm(t("移除插件配置","Remove plugin configuration"),
                        t("只能删除该插件的受管配置，不卸载程序或删除用户文件。","Only remove this plugin's managed config; do not uninstall programs or delete user files."),
                        ()->{d.dismiss();mutate("remove",m.id,EMPTY);});
            });
        }
        button(p,t("关闭","Close"),false,d::dismiss);
    }
    private void showUpdate(Manifest old,Manifest next){
        if(!active()||!old.id.equals(next.id))return;
        LinearLayout p=a.line(true);a.title(p,t("审核更新","Review update"));
        a.text(p,old.id+" · "+old.version+" → "+next.version,15,a.sub,true);
        a.text(p,t("候选清单如下。更新已启用的配置可能触发重载。","Candidate manifest below. Updating an enabled config may trigger reload."),14,a.sub,false);
        explain(p,next);
        Dialog d=a.sheet(p);d.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        button(p,t("确认更新","Confirm update"),true,()->{
            if(!d.isShowing()||!active())return;
            confirm(t("应用已审核清单","Apply reviewed manifest"),t("仅更新该插件的受管片段，保留启用状态。","Update only this plugin's managed fragment, preserving enabled state."),()->{d.dismiss();mutate("update",next.id,next.raw);});
        });
        button(p,t("取消","Cancel"),false,d::dismiss);
    }
    private static final class ImportReview {
        final Manifest candidate,existing;
        ImportReview(Manifest candidate,Manifest existing){this.candidate=candidate;this.existing=existing;}
    }
    private ImportReview inspectImport(byte[] bytes) throws Exception{
        Manifest candidate=read("inspect-file","",bytes);
        JSONArray local=object(call("list","",EMPTY)).getJSONArray("plugins");
        for(int n=0;n<local.length();n++){
            JSONObject entry=local.optJSONObject(n);
            if(entry!=null&&candidate.id.equals(entry.optString("id")))
                return new ImportReview(candidate,read("inspect",candidate.id,EMPTY));
        }
        return new ImportReview(candidate,null);
    }
    private void importManifest(){
        if(!active()||busy)return;
        LinearLayout p=a.line(true);a.title(p,t("导入本地 manifest","Import local manifest"));
        a.text(p,t("粘贴已审核的 JSON，CLI 检查规范并显示完整声明；安装默认禁用。","Paste reviewed JSON. The CLI validates the schema and displays its declarations; install is disabled."),14,a.sub,false);
        EditText input=a.add(p,new EditText(a));
        input.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_MULTI_LINE|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        input.setTextColor(a.ink);input.setTypeface(Typeface.MONOSPACE);input.setMinLines(6);input.setMaxLines(12);
        input.setFilters(new android.text.InputFilter[]{new android.text.InputFilter.LengthFilter(PluginCommand.LIMIT)});
        input.setSaveEnabled(false);input.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
        input.setBackground(a.box(a.soft,12));a.pad(input,12,12);
        Dialog d=a.sheet(p);d.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        button(p,t("验证并预览","Validate and preview"),true,()->{
            if(!d.isShowing()||busy||!active())return;
            byte[] bytes=input.getText().toString().getBytes(StandardCharsets.UTF_8);
            if(bytes.length==0||bytes.length>PluginCommand.LIMIT){input.setError(t("清单为空或超过 128 KiB","Empty manifest or exceeds 128 KiB"));return;}
            work(t("验证清单…","Validating manifest…"),()->inspectImport(bytes),review->{
                d.dismiss();
                if(review.existing==null)showDetails(review.candidate,false,false);
                else showUpdate(review.existing,review.candidate);
            });
        });
        button(p,t("取消","Cancel"),false,d::dismiss);
    }
}
