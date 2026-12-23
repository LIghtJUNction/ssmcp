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
    private boolean typed;
    private String t(String zh,String en){return a.lang(zh,en);}
    PluginSheet(Main host){
        a=host;
        LinearLayout page=a.line(true);
        TextView eyebrow=a.text(page,t("SSMCP · 本机工作台","SSMCP · LOCAL WORKBENCH"),12,a.blue,true);
        eyebrow.setLetterSpacing(.07f);
        a.space(page,6);
        a.title(page,t("本机插件","Local plugins"));
        a.text(page,t("管理受管插件，独立更新运行环境。","Manage local configurations and runtime companions."),15,a.sub,false);
        a.space(page,12);
        status=a.text(page,"",14,a.sub,false);
        status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        rows=a.add(page,a.line(true));
        boolean root=Setup.rootMode(a);
        if(root){
            a.row(page,"refresh",t("检查本机插件","Check local plugins"),t("需要新版模块 CLI 和 Root 授权","Requires a newer module CLI and root authorization"),a.sub,this::reload);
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
        final JSONObject runtime;
        final boolean typed;
        Catalog(JSONArray l,JSONArray o,JSONObject r,boolean t){local=l;official=o;runtime=r;typed=t;}
    }
    private void reload(){
        work(t("读取插件配置…","Reading plugin configuration…"),()->{
            JSONArray local=object(call("list","",EMPTY)).getJSONArray("plugins");
            JSONArray official=object(call("search","",EMPTY)).getJSONArray("plugins");
            JSONObject runtime=null;boolean modern=false;
            try{
                JSONObject next=object(call("runtimes","",EMPTY));
                JSONArray values=next.getJSONArray("runtimes");
                for(int n=0;n<values.length();n++){
                    JSONObject item=values.optJSONObject(n);
                    if(item!=null&&"ssmcp-unix".equals(item.optString("id"))&&"android-runtime".equals(item.optString("kind")))runtime=item;
                }
                if(next.optBoolean("supported")&&"android".equals(next.optString("platform"))){
                    JSONObject preview=object(call("registry-reviewed","p2mcp",EMPTY));
                    modern=PluginCommand.fingerprint(preview.optString("fingerprint"))
                        &&"p2mcp".equals(preview.getJSONObject("manifest").optString("id"));
                }
            }catch(Exception ignored){/* Existing modules have no runtimes verb. */}
            return new Catalog(local,official,runtime,modern);
        },this::render);
    }
    private void render(Catalog catalog){
        rows.removeAllViews();registry.clear();typed=catalog.typed;
        a.section(rows,t("运行环境","Runtime companions"));
        if(catalog.runtime!=null){
            JSONObject runtime=catalog.runtime;
            String active=runtime.optString("active","unknown"), companion=runtime.optString("companion_status","unknown");
            String label=runtimeLabel(active,companion);
            pluginRow(rows,"terminal",t("UNIX 命令行环境","UNIX command-line runtime"),label,a.sub,()->showRuntime(runtime));
        }else a.text(rows,t("当前模块未提供运行环境状态，请从模块管理器查看。","The installed module does not expose runtime status. Check its module manager."),14,a.sub,false);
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
            pluginRow(rows,enabled?"yes":"doc",label,id+" · "+(enabled?t("配置启用","Config enabled"):t("配置禁用","Config disabled")),a.sub,
                    ()->detail(id,true,enabled));
        }
        if(installed.isEmpty())a.text(rows,t("暂无已安装插件","No installed plugins"),14,a.sub,false);
        a.section(rows,t("内置官方注册表","Bundled official registry"));
        for(int n=0;n<catalog.official.length();n++){
            JSONObject v=catalog.official.optJSONObject(n);if(v==null)continue;
            String id=v.optString("id");if(!PluginCommand.id(id))continue;
            if(installed.contains(id))continue;
            pluginRow(rows,"doc",v.optString("name",id)+" · "+v.optString("version"),id+" · "+t("未安装","Not installed"),a.blue,
                    ()->detail(id,false,false));
        }
        if(PluginCommand.supportsMutation(typed,"install-local")){
            a.row(rows,"doc",t("导入新清单 JSON","Import a new manifest"),t("本地审核；仅安装禁用的全新配置","Review locally; install only a new disabled configuration"),a.sub,this::importManifest);
            status.setText(t("已读取本机配置 · 未探测上游运行状态","Local configurations loaded · Runtime readiness not checked"));
        }else status.setText(t("旧模块仅支持查看、禁用和移除。升级后才能安装、导入、启用或更新。",
                "Older module: view, disable and remove only. Upgrade to install, import, enable or update."));
    }
    private void pluginRow(LinearLayout parent,String glyph,String name,String detail,int color,Runnable action){
        LinearLayout row=a.add(parent,a.line(false));row.setMinimumHeight(a.dp(66));a.pad(row,0,9);
        a.put(row,a.new Symbol(glyph,color),a.dp(32),a.dp(44),0);
        a.space(row,12);
        LinearLayout content=a.put(row,a.line(true),0,a.wrap,1);
        a.text(content,name,16.5f,a.ink,true).setMaxLines(2);
        a.space(content,4);
        a.text(content,detail,13,a.sub,false).setMaxLines(3);
        a.put(row,a.new Symbol("next",a.sub),a.dp(24),a.dp(30),0);
        a.hit(row,0,12,action);
        View line=new View(a);line.setBackgroundColor(a.hair);a.put(parent,line,a.full,a.dp(1),0);
    }
    private String runtimeLabel(String active,String companion){
        String source;
        switch(active){
            case "bundled":source=t("内置环境","Bundled");break;
            case "companion":source=t("独立模块生效","Companion active");break;
            case "both":source=t("内置和独立环境一致","Both verified");break;
            case "missing":source=t("环境缺失","Missing");break;
            case "incomplete":source=t("环境不完整","Incomplete");break;
            default:source=t("未验证","Unverified");
        }
        String addon;
        switch(companion){
            case "ready":addon=t("独立模块已就绪","Companion ready");break;
            case "not_installed":addon=t("独立模块未安装","Companion not installed");break;
            case "disabled":addon=t("独立模块已禁用","Companion disabled");break;
            case "incompatible":addon=t("独立模块不兼容","Companion incompatible");break;
            default:addon=t("独立模块未验证","Companion unverified");
        }
        return source+" · "+addon;
    }
    private void showRuntime(JSONObject runtime){
        if(!active())return;
        LinearLayout p=a.line(true);a.title(p,t("UNIX 命令行环境","UNIX command-line runtime"));
        a.text(p,runtimeLabel(runtime.optString("active"),runtime.optString("companion_status")),15,a.sub,false);
        a.space(p,8);
        if(!runtime.isNull("core_version")&&runtime.has("core_version"))a.text(p,t("核心模块 ","Core module ")+runtime.optString("core_version"),14,a.sub,false);
        if(!runtime.isNull("companion_version")&&runtime.has("companion_version"))a.text(p,t("独立模块 ","Companion ")+runtime.optString("companion_version"),14,a.sub,false);
        if(!runtime.optBoolean("core_helpers_match"))a.text(p,t("运行辅助工具尚未验证。","Runtime helpers are not verified."),14,a.red,true);
        a.section(p,t("Bash 与 sudo 策略","Bash and sudo policy"));
        a.text(p,t("通过 Magisk / KernelSU 的 SSMCP 操作页 → 插件 → UNIX 配置编辑 shell.toml。运行组件与 MCP 清单独立管理。",
            "Edit shell.toml in the SSMCP module Action → Plugins → UNIX Configuration. The runtime is managed separately from MCP manifests."),14,a.sub,false);
        a.row(p,"settings",t("打开模块配置","Open module configuration"),
            t("在模块操作页的 UNIX 插件中编辑","Edit in the UNIX plugin on the module Action page"),a.blue,()->work(
                t("正在打开模块操作页…","Opening module Action…"),ModuleControl::openRuntimePolicy,r->{
                    status.setText(r.ok()?t("模块操作页启动请求已发送","Module Action launch requested"):
                        t("无法打开模块操作页，请在模块管理器手动打开","Could not open module Action. Open it from the module manager."));
                }));
        a.row(p,"link",t("独立模块官方发行版","Companion releases"),t("通过模块管理器安装、更新或移除","Install, update or remove in your module manager"),a.blue,()->{
            if(!active())return;
            try{a.startActivity(new android.content.Intent(android.content.Intent.ACTION_VIEW,
                android.net.Uri.parse("https://github.com/LIghtJUNction/ssmcp-android-unix/releases/latest")));}
            catch(Exception e){a.note(t("找不到浏览器","No browser available"));}
        });
        Dialog d=a.sheet(p);d.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        button(p,t("关闭","Close"),false,d::dismiss);
    }
    private static final class Manifest {
        final String id,version,config,name,description,fingerprint;
        final byte[] raw;
        Manifest(String text) throws Exception {
            JSONObject answer=new JSONObject(text);
            JSONObject nested=answer.optJSONObject("manifest");
            JSONObject data=nested==null?answer:nested;
            String digest=nested==null?null:answer.optString("fingerprint");
            if(nested!=null&&!PluginCommand.fingerprint(digest))throw new java.io.IOException();
            fingerprint=digest;
            id=data.getString("id");version=data.getString("version");
            config=data.getString("config");name=data.getString("name");description=data.getString("description");
            if(!PluginCommand.id(id))throw new java.io.IOException();
            raw=(nested==null?text:data.toString()).getBytes(StandardCharsets.UTF_8);
            if(raw.length>PluginCommand.LIMIT||raw.length==0)throw new java.io.IOException();
        }
    }
    private Manifest read(String mode,String id,byte[] manifest) throws Exception {
        ModuleControl.Raw r=call(mode,id,manifest);
        if(!r.ok())throw new java.io.IOException();
        Manifest value=new Manifest(r.output);
        if(mode.endsWith("-reviewed")&&!PluginCommand.fingerprint(value.fingerprint))throw new java.io.IOException();
        if(!id.isEmpty()&&!id.equals(value.id))throw new java.io.IOException();
        return value;
    }
    private void detail(String id,boolean installed,boolean enabled){
        work(t("读取清单…","Reading manifest…"),()->{
            Manifest m=read(installed?(typed?"inspect-reviewed":"inspect"):(typed?"registry-reviewed":"registry"),id,EMPTY);
            JSONObject schema=null;
            if(typed&&installed){
                try{schema=object(call("config",id,EMPTY));}catch(Exception ignored){}
            }
            return new Object[]{m,schema};
        },result->showDetails((Manifest)result[0],installed,enabled,true,(JSONObject)result[1]));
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
        a.space(p,6);
        if(primary){a.add(p,a.button(label,true,action));return;}
        TextView text=a.type(label,15,a.blue,true);text.setMinHeight(a.dp(48));text.setGravity(Gravity.CENTER_VERTICAL);
        a.pad(text,0,9);a.hit(text,0,12,action);a.add(p,text);
    }
    private void confirm(String title,String text,Runnable action){
        if(!active()||busy)return;
        android.app.AlertDialog d=new android.app.AlertDialog.Builder(a).setTitle(title).setMessage(text)
                .setNegativeButton(t("取消","Cancel"),null)
                .setPositiveButton(t("确认","Confirm"),(dialog,w)->{if(active()&&!busy)action.run();}).create();
        d.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        d.show();
    }
    private void mutate(String op,String id){
        if(!PluginCommand.supportsMutation(false,op))return;
        work(t("正在修改配置…","Changing configuration…"),()->call(op,id,EMPTY),r->{
            if(!r.ok()){
                status.setText(r.code==47?t("清单在审核后已变化，请重新查看。","Manifest changed after review. Inspect it again."):
                        t("修改失败；检查冲突、Root 权限、模块及 config.d。","Change failed; check conflicts, root access, module and config.d."));
                return;
            }
            // Never infer that an enabled process is online from a config receipt.
            reload();
        });
    }
    private void mutateReviewed(String op,Manifest manifest){
        if(!PluginCommand.supportsMutation(typed,op)||!PluginCommand.fingerprint(manifest.fingerprint))return;
        work(t("正在应用已审核配置…","Applying reviewed configuration…"),()->ModuleControl.pluginReviewed(op,manifest.id,manifest.fingerprint),r->{
            if(!r.ok()){
                status.setText(t("结果未确认；请刷新并重新审核清单。","Result not confirmed; refresh and review the manifest again."));return;
            }
            reload();
        });
    }
    private void installLocal(Manifest manifest){
        if(!PluginCommand.supportsMutation(typed,"install-local")||!PluginCommand.fingerprint(manifest.fingerprint))return;
        work(t("正在安装禁用配置…","Installing disabled configuration…"),()->ModuleControl.pluginInstallLocal(
                manifest.fingerprint,manifest.raw),r->{
            if(!r.ok()){
                status.setText(t("未确认安装；清单可能已安装或已变化，请刷新。","Install not confirmed. The ID may already exist or the review changed; refresh."));return;
            }
            reload();
        });
    }
    private void showDetails(Manifest m,boolean installed,boolean enabled,boolean official,JSONObject schema){
        if(!active())return;
        LinearLayout p=a.line(true);a.title(p,m.name);explain(p,m);
        Dialog d=a.sheet(p);d.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        if(!installed){
            if(typed&&PluginCommand.fingerprint(m.fingerprint))button(p,t("安装配置（禁用）","Install configuration (disabled)"),true,()->{
            if(!d.isShowing()||!active())return;
            confirm(t("安装禁用配置","Install disabled configuration"),t("只写入受管配置，不安装上游程序，也不启用。","Only a managed configuration is written; no upstream installation or activation."),()->{
                d.dismiss();
                if(official&&registry.contains(m.id))mutateReviewed("install-reviewed",m);else installLocal(m);});
            });
            else a.text(p,t("请更新模块后再安装配置。","Update the module before installing a configuration."),14,a.sub,false);
        }else {
            if(enabled||(typed&&PluginCommand.fingerprint(m.fingerprint)))button(p,enabled?t("禁用配置","Disable configuration"):t("启用已审核配置","Enable reviewed configuration"),true,()->{
                if(!d.isShowing()||!active())return;
                confirm(enabled?t("禁用插件","Disable plugin"):t("启用插件","Enable plugin"),
                        enabled?t("禁用该受管片段，不卸载程序。","Disable this managed fragment; does not uninstall the program."):
                                t("确认以上完整命令、资源和挂载。程序可继承 Root 发布进程权限及环境。","Confirm the full commands, resources and mounts above. Programs may inherit root publisher permissions and environment."),
                        ()->{d.dismiss();if(enabled)mutate("disable",m.id);else mutateReviewed("enable-exact",m);});
            });
            else a.text(p,t("要安全启用，请更新 SSMCP 模块以使用原子清单审核。","Update the SSMCP module for atomic manifest review before enabling."),14,a.sub,false);
            if(schema!=null)portEditor(p,d,m,enabled,schema);
            if(typed&&registry.contains(m.id))button(p,t("预览官方更新","Preview official update"),false,()->{
                if(!d.isShowing()||!active())return;
                work(t("读取候选清单…","Reading candidate manifest…"),()->read("update-preview-reviewed",m.id,EMPTY),next->{
                    d.dismiss();showUpdate(m,next);
                });
            });
            button(p,t("移除受管配置","Remove managed configuration"),false,()->{
                if(!d.isShowing()||!active())return;
                confirm(t("移除插件配置","Remove plugin configuration"),
                        t("只能删除该插件的受管配置，不卸载程序或删除用户文件。","Only remove this plugin's managed config; do not uninstall programs or delete user files."),
                        ()->{d.dismiss();mutate("remove",m.id);});
            });
        }
        button(p,t("关闭","Close"),false,d::dismiss);
    }
    private void portEditor(LinearLayout p,Dialog d,Manifest m,boolean enabled,JSONObject schema){
        if(!PluginCommand.supportsMutation(typed,"configure-port"))return;
        if(!m.id.equals(schema.optString("id"))||!"installed".equals(schema.optString("source"))||schema.optInt("schema_version")!=1)return;
        JSONArray fields=schema.optJSONArray("fields");if(fields==null)return;
        for(int n=0;n<fields.length();n++){
            JSONObject f=fields.optJSONObject(n);
            if(f==null||!"p2mcp".equals(m.id)||!"port".equals(f.optString("key"))
                    ||!"integer".equals(f.optString("type"))||f.optInt("minimum")!=1||f.optInt("maximum")!=65535
                    ||!f.optBoolean("mutable_when_disabled"))continue;
            int previous=f.optInt("value");if(previous<1||previous>65535)return;
            a.section(p,t("本地端口","Loopback port"));
            if(enabled||!schema.has("enabled")||schema.isNull("enabled")||schema.optBoolean("enabled",true)){
                a.text(p,t("先禁用配置，修改后再审核启用。","Disable the configuration before editing; review again to enable."),14,a.sub,false);return;
            }
            EditText input=a.input(t("端口 1–65535","Port 1–65535"));a.add(p,input);
            input.setInputType(InputType.TYPE_CLASS_NUMBER);input.setText(Integer.toString(previous));
            input.setFilters(new android.text.InputFilter[]{new android.text.InputFilter.LengthFilter(5)});
            button(p,t("保存端口","Save port"),false,()->{
                if(!d.isShowing()||!active()||busy||!PluginCommand.supportsMutation(typed,"configure-port"))return;
                int value;try{value=Integer.parseInt(input.getText().toString());}catch(NumberFormatException e){value=0;}
                if(value<1||value>65535){input.setError(t("端口必须为 1–65535","Port must be 1–65535"));return;}
                final int next=value;if(next==previous)return;
                confirm(t("保存禁用配置","Save disabled configuration"),t("仅修改本地回环端口，不会启用或安装程序。","Only update the loopback port; do not enable or install programs."),()->work(
                    t("正在保存端口…","Saving port…"),()->ModuleControl.pluginPort(m.id,previous,next),r->{
                        if(!r.ok()){input.setError(t("保存失败，请重新读取配置。","Save failed. Read the current configuration again."));return;}
                        d.dismiss();reload();
                    }));
            });return;
        }
    }
    private void showUpdate(Manifest old,Manifest next){
        if(!active()||!PluginCommand.supportsMutation(typed,"update-reviewed")||!old.id.equals(next.id)
                ||!registry.contains(next.id)||!PluginCommand.fingerprint(next.fingerprint))return;
        LinearLayout p=a.line(true);a.title(p,t("审核更新","Review update"));
        a.text(p,old.id+" · "+old.version+" → "+next.version,15,a.sub,true);
        a.text(p,t("候选清单如下。更新已启用的配置可能触发重载。","Candidate manifest below. Updating an enabled config may trigger reload."),14,a.sub,false);
        explain(p,next);
        Dialog d=a.sheet(p);d.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        button(p,t("确认更新","Confirm update"),true,()->{
            if(!d.isShowing()||!active())return;
            confirm(t("应用已审核清单","Apply reviewed manifest"),t("仅更新该插件的受管片段，保留启用状态。","Update only this plugin's managed fragment, preserving enabled state."),()->{d.dismiss();mutateReviewed("update-reviewed",next);});
        });
        button(p,t("取消","Cancel"),false,d::dismiss);
    }
    private static final class ImportReview {
        final Manifest candidate;
        final boolean existing;
        ImportReview(Manifest candidate,boolean existing){this.candidate=candidate;this.existing=existing;}
    }
    private ImportReview inspectImport(byte[] bytes) throws Exception{
        if(!PluginCommand.supportsMutation(typed,"install-local"))throw new java.io.IOException();
        Manifest candidate=read("inspect-file-reviewed","",bytes);
        JSONArray local=object(call("list","",EMPTY)).getJSONArray("plugins");
        for(int n=0;n<local.length();n++){
            JSONObject entry=local.optJSONObject(n);
            if(entry!=null&&candidate.id.equals(entry.optString("id")))
                return new ImportReview(candidate,true);
        }
        return new ImportReview(candidate,false);
    }
    private void importManifest(){
        if(!active()||busy||!PluginCommand.supportsMutation(typed,"install-local"))return;
        LinearLayout p=a.line(true);a.title(p,t("导入本地 manifest","Import local manifest"));
        a.text(p,t("粘贴新清单 JSON。CLI 校验完整声明与指纹；只安装禁用的新配置，不覆盖已安装插件。","Paste a new manifest. The CLI validates declarations and fingerprint; install disabled only, never overwrite an installed plugin."),14,a.sub,false);
        EditText input=a.add(p,new EditText(a));
        input.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_MULTI_LINE|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        input.setTextColor(a.ink);input.setTypeface(Typeface.MONOSPACE);input.setMinLines(6);input.setMaxLines(12);
        input.setFilters(new android.text.InputFilter[]{new android.text.InputFilter.LengthFilter(PluginCommand.LIMIT)});
        input.setSaveEnabled(false);input.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
        input.setBackground(a.box(a.soft,12));a.pad(input,12,12);
        Dialog d=a.sheet(p);d.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        button(p,t("验证并预览","Validate and preview"),true,()->{
            if(!d.isShowing()||busy||!active()||!PluginCommand.supportsMutation(typed,"install-local"))return;
            byte[] bytes=input.getText().toString().getBytes(StandardCharsets.UTF_8);
            if(bytes.length==0||bytes.length>PluginCommand.LIMIT){input.setError(t("清单为空或超过 128 KiB","Empty manifest or exceeds 128 KiB"));return;}
            work(t("验证清单…","Validating manifest…"),()->inspectImport(bytes),review->{
                if(review.existing){
                    input.setError(t("此 ID 已安装。原子本地清单更新尚未提供；请从官方预设更新，或使用本机 CLI 管理自定义清单。",
                        "This ID already exists. Atomic local-manifest update is not offered yet; use official preset update or the local CLI for custom manifests."));
                    return;
                }
                d.dismiss();showDetails(review.candidate,false,false,false,null);
            });
        });
        button(p,t("取消","Cancel"),false,d::dismiss);
    }
}
