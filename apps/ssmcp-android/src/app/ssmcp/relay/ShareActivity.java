package app.ssmcp.relay;

import android.content.*;
import android.net.Uri;
import android.os.*;
import android.system.Os;
import android.system.OsConstants;
import android.system.StructStat;
import android.view.*;
import android.widget.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import org.json.*;

/** A system share is a user-selected local file capability, not an upload.
 * Resolve only an actually readable regular file descriptor, never _data,
 * a guessed DocumentsContract path or an untrusted intent path string.
 */
public final class ShareActivity extends Surface {
    private LinearLayout panel;
    private boolean started;
    private String text(String zh,String en){return lang(zh,en);}
    @Override protected void onCreate(Bundle state){
        super.onCreate(state);
        ScrollView scroll=new ScrollView(this);scroll.setFillViewport(true);
        panel=line(true);panel.setBackgroundColor(bg);pad(panel,24,24);scroll.addView(panel);
        setContentView(scroll);
        title(panel,text("临时文件引用","Temporary file references"));
        space(panel,16);
    }
    @Override protected void onResume(){
        super.onResume();
        if(!gate.blocked())begin();
    }
    @Override void afterUnlock(){begin();}
    private void begin(){
        if(started || isFinishing())return;started=true;
        if(!Setup.rootMode(this)){
            error(text("当前仅支持 Root 发布模式。请先在 SSMCP 配置本机 Root 服务。",
                "This version requires Root publishing mode. Set up the local root service in SSMCP first."));
            return;
        }
        final List<Uri> selected;
        try{selected=uris(getIntent());}
        catch(Exception e){error(text("没有可共享的文件，或一次选择超过 32 个文件。",
                "No shareable files were selected, or more than 32 files were selected."));return;}
        text(panel,text("正在检查原文件位置…","Checking original file locations…"),15,sub,false);
        new Thread(()->{
            try{
                JSONArray files=new JSONArray();
                List<String> paths=new ArrayList<>();
                for(Uri uri:selected){
                    if(!"content".equals(uri.getScheme()) && !"file".equals(uri.getScheme()))
                        throw new SecurityException("Unsupported URI");
                    try(ParcelFileDescriptor descriptor=getContentResolver().openFileDescriptor(uri,"r")){
                        if(descriptor==null)throw new SecurityException("No readable file");
                        StructStat stat=Os.fstat(descriptor.getFileDescriptor());
                        if(!OsConstants.S_ISREG(stat.st_mode))
                            throw new SecurityException("Not a local regular file");
                        String source=Os.readlink("/proc/self/fd/"+descriptor.getFd());
                        // Reject deleted/anonymous handles, private app data, proc
                        // descriptors and synthetic/cloud streams. Never guess paths.
                        if(!localStorage(source))throw new SecurityException("Not a stable shared-storage file");
                        files.put(new JSONObject().put("source",source)
                                .put("device",stat.st_dev).put("inode",stat.st_ino));
                        paths.add(source);
                    }
                }
                runOnUiThread(()->gate.whenUnlocked(()->{
                    if(!isFinishing()&&!isDestroyed())confirm(paths,files);
                }));
            }catch(Exception e){runOnUiThread(()->gate.whenUnlocked(()->{
                if(!isFinishing()&&!isDestroyed())error(text("无法取得原文件的有效本地位置。请从系统文件管理器分享已保存的本地文件；不会自动复制云端文件或临时数据流。",
                        "No stable, readable local file location was available. Share a saved local file from the file manager; cloud or temporary streams will not be copied."));
            }));}
        },"SSMCP-share-inspect").start();
    }

    static boolean localStorage(String source){
        if(source==null || source.length()>4096 || source.endsWith(" (deleted)") ||
                source.indexOf('\n')>=0 || source.indexOf('\r')>=0 || source.indexOf('\0')>=0)
            return false;
        // Android storage paths differ with FUSE and vendor mount namespaces.
        // All are verified again against the actual descriptor's device/inode.
        return source.startsWith("/storage/") || source.startsWith("/mnt/user/") ||
                source.startsWith("/mnt/runtime/") || source.startsWith("/mnt/pass_through/") ||
                source.startsWith("/sdcard/");
    }
    @SuppressWarnings("deprecation")
    private static List<Uri> uris(Intent intent){
        if(intent==null || (!Intent.ACTION_SEND.equals(intent.getAction()) &&
                !Intent.ACTION_SEND_MULTIPLE.equals(intent.getAction())))throw new IllegalArgumentException();
        LinkedHashSet<Uri> result=new LinkedHashSet<>();
        if(Intent.ACTION_SEND.equals(intent.getAction())){
            Uri uri=intent.getParcelableExtra(Intent.EXTRA_STREAM);if(uri!=null)result.add(uri);
        }else{
            ArrayList<Uri> list=intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
            if(list!=null)result.addAll(list);
        }
        ClipData clip=intent.getClipData();
        if(clip!=null){
            if(clip.getItemCount()>32)throw new IllegalArgumentException();
            for(int i=0;i<clip.getItemCount();i++){
                Uri uri=clip.getItemAt(i).getUri();if(uri!=null)result.add(uri);
            }
        }
        if(result.contains(null)||result.isEmpty()||result.size()>32)throw new IllegalArgumentException();
        return new ArrayList<>(result);
    }
    private void reset(String heading){
        panel.removeAllViews();title(panel,heading);space(panel,16);
    }
    private void error(String message){
        reset(text("无法分享","Cannot share"));
        text(panel,message,16,sub,false);space(panel,24);
        add(panel,button(text("关闭","Close"),true,this::finish));
    }
    private void confirm(List<String> paths,JSONArray files){
        reset(text("分享原文件引用","Share original file references"));
        text(panel,text("仅开放以下文件的只读引用，24 小时后自动失效。不会复制、上传或删除原文件。已连接的中继仍按现有设备授权访问。",
                "Expose only the following read-only file references for 24 hours. No file is copied, uploaded or deleted. Connected relays retain their existing device permissions."),15,sub,false);
        for(String path:paths){space(panel,12);TextView label=text(panel,path,14,ink,false);label.setTextIsSelectable(true);}
        space(panel,24);
        TextView send=add(panel,button(text("分享 24 小时","Share for 24 hours"),true,()->publish(files)));
        send.setFilterTouchesWhenObscured(true);
        space(panel,10);add(panel,button(text("取消","Cancel"),false,this::finish));
    }
    private void publish(JSONArray files){
        if(gate.blocked())return;
        reset(text("正在创建引用…","Creating references…"));
        new Thread(()->{
            // Fixed command; all file paths/identities travel as structured stdin.
            ModuleControl.Raw response=ModuleControl.config("share-files",files.toString().getBytes(StandardCharsets.UTF_8));
            runOnUiThread(()->gate.whenUnlocked(()->{
                if(isFinishing()||isDestroyed())return;
                if(!response.ok()){
                    error(text("未能创建引用。请确认本机 Root 服务已升级到支持临时引用的版本，并且原文件仍存在。",
                            "Could not create references. Ensure the root publisher has temporary-reference support and that the selected files still exist."));return;
                }
                try{
                    JSONArray rows=new JSONObject(response.output).getJSONArray("files");
                    ArrayList<String> values=new ArrayList<>();
                    for(int i=0;i<rows.length();i++){
                        JSONObject row=rows.getJSONObject(i);
                        JSONArray aliases=row.optJSONArray("references");
                        if(aliases==null)values.add(row.getString("reference"));
                        else for(int j=0;j<aliases.length();j++)values.add(aliases.getString(j));
                    }
                    success(values);
                }catch(Exception e){error(text("无法读取引用结果。请在设备资源的 shared-files 中检查。",
                        "Could not read the reference result. Check shared-files in the device resources."));}
            }));
        },"SSMCP-share-publish").start();
    }
    private void success(List<String> references){
        reset(text("文件引用已创建","File references created"));
        text(panel,text("24 小时后自动失效。不同中继可能使用不同设备名，复制与 Agent 当前中继匹配的引用。",
                "Expires after 24 hours. Different relays may use different device names; copy the references matching the agent’s current relay."),15,sub,false);
        for(String ref:references){space(panel,14);TextView v=text(panel,ref,14,ink,false);v.setTextIsSelectable(true);}
        space(panel,24);
        add(panel,button(text("复制全部引用","Copy all references"),true,()->{
            getSystemService(android.content.ClipboardManager.class).setPrimaryClip(ClipData.newPlainText("SSMCP",String.join("\n",references)));
            note(text("已复制","Copied"));
        }));
        space(panel,10);add(panel,button(text("完成","Done"),false,this::finish));
    }
}
