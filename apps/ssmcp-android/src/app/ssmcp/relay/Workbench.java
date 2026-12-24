package app.ssmcp.relay;

import android.app.*;
import android.content.*;
import android.database.Cursor;
import android.graphics.Typeface;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.net.Uri;
import android.os.Build;
import android.provider.OpenableColumns;
import android.text.InputType;
import android.view.*;
import android.widget.*;
import java.io.*;
import java.util.concurrent.*;
import java.util.function.Consumer;
import java.util.regex.Pattern;

/** Per-activity tools. A picker can only finish the action for the login that opened it. */
final class Workbench {
    private static final Pattern INTERPRETER=Pattern.compile(".*/!?(?:ba|da|z|a|k|mk|fi)?sh");
    final Main host;
    final ExecutorService io = Executors.newFixedThreadPool(2);
    private final Runnable changed;
    private static final int UP = 5143, DOWN = 5144;
    private Pane pane;
    private Pane imagePreview;
    private Future<?> imageTask;
    private Pick pending;
    private Runnable deferred;
    private boolean closed;

    Workbench(Main host,Runnable changed) { this.host=host;this.changed=changed; }

    void close() {
        closed=true;
        pending=null;
        deferred=null;
        if (pane!=null) pane.dismiss();
        io.shutdownNow();
    }

    static boolean interpreter(String path) {
        return INTERPRETER.matcher(path).matches();
    }

    void terminal(Relay relay,String path) {
        if (relay!=null && pane==null) new MountShell(this,relay,path);
    }

    void device(Relay relay,String path) {
        if (relay!=null && path.startsWith("/_hosts/") && MountFiles.segment(path.substring(8)))
            new DeviceControl(this,relay,path);
    }

    private String t(String zh,String en) { return host.lang(zh,en); }

    private static final class Pick {
        final Relay relay;
        final String path,epoch;
        final int request,previewContext;
        Pick(Relay relay,String path,int request) { this(relay,path,request,-1); }
        Pick(Relay relay,String path,int request,int previewContext) {
            this.relay=relay;this.path=path;this.request=request;epoch=relay.cacheEpoch();
            this.previewContext=previewContext;
        }
        boolean valid(Main host){
            return previewContext<0?relay.current(epoch):host.selectedPreview(relay,epoch,previewContext);
        }
        boolean preview(){return previewContext>=0;}
    }

    void actions(LinearLayout parent,Relay relay,String path,boolean file) {
        LinearLayout bar=host.add(parent,host.line(false));
        host.space(parent,2);
        if (file) {
            action(bar,t("编辑","Edit"),()->edit(new Pick(relay,path,0),false));
            action(bar,t("下载","Download"),()->pick(new Pick(relay,path,DOWN)));
        } else {
            action(bar,t("新建文本","New text"),()->edit(new Pick(relay,path,0),true));
            action(bar,t("上传","Upload"),()->pick(new Pick(relay,path,UP)));
            host.put(bar,host.icon("terminal",host.ink,t("MCP 终端","MCP shell"),
                    ()->terminal(relay,path.endsWith("/")?path:path+"/")),host.dp(48),host.dp(48),0);
        }
        host.fill(bar);
    }

    private void action(LinearLayout bar,String label,Runnable run) {
        TextView v=host.put(bar,host.type(label,15,host.blue,true),host.wrap,host.dp(48),0);
        v.setGravity(Gravity.CENTER);
        host.pad(v,12,0);
        host.hit(v,0,20,run);
    }

    private void pick(Pick p) {
        if (pending!=null) return;
        boolean upload=p.request==UP;
        Intent intent=new Intent(upload?Intent.ACTION_OPEN_DOCUMENT:Intent.ACTION_CREATE_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType(upload?"*/*":"application/octet-stream");
        if (!upload) intent.putExtra(Intent.EXTRA_TITLE,basename(p.path));
        pending=p;
        try { host.startActivityForResult(intent,p.request); }
        catch (ActivityNotFoundException | SecurityException e) {
            pending=null;
            host.note(t("系统文件选择器不可用","No document picker available."));
        }
    }

    private static String basename(String path) { return path.substring(path.lastIndexOf('/')+1); }

    void result(int request,int result,Intent data) {
        final Pick p=pending;
        if (p==null || request!=p.request) return;
        pending=null;
        if (result!=Activity.RESULT_OK || data==null || data.getData()==null || closed) return;
        if (!p.valid(host)) {host.note(t("登录已变更，请重试","Account changed. Try again."));return;}
        Uri uri=data.getData();
        if (!ContentResolver.SCHEME_CONTENT.equals(uri.getScheme()) || uri.getAuthority()==null) {
            host.note(t("请选择系统文档","Choose a document from the system picker."));
            return;
        }
        deferred=()->{
            if (closed || !p.valid(host)) return;
            if (request==UP) upload(p,uri);
            else download(p,uri);
        };
        if (!host.gate.blocked()) afterUnlock();
    }

    void afterUnlock() {
        Runnable action=deferred;
        deferred=null;
        if (action!=null) action.run();
    }

    private String displayName(Uri uri) {
        try (Cursor c=host.getContentResolver().query(uri,new String[]{OpenableColumns.DISPLAY_NAME},null,null,null)) {
            if (c!=null && c.moveToFirst() && !c.isNull(0)) {
                String name=c.getString(0);
                if (MountFiles.segment(name)) return name;
            }
        } catch (RuntimeException ignored) { /* Provider may omit a name. */ }
        return "";
    }

    private String child(Pick p,EditText name) {
        String s=name.getText().toString();
        if (!MountFiles.segment(s)) {
            name.setError(t("请输入有效的单个文件名","Enter one valid file name."));
            return null;
        }
        return ("/".equals(p.path)?"":p.path)+"/"+s;
    }

    private void upload(Pick p,Uri uri) {
        LinearLayout body=host.line(true);
        host.text(body,t("上传到","Upload to"),23,host.ink,true);
        host.space(body,8);
        host.text(body,p.relay.label+"  ·  "+p.path,14,host.sub,false);
        host.space(body,18);
        EditText name=host.add(body,host.input(t("文件名","File name")));
        host.space(body,8);
        host.text(body,t("保留已有文件，同名时停止上传","Existing files are kept. Choose a unique name."),13,host.sub,false);
        host.space(body,16);
        TextView submit=host.add(body,host.button(t("上传","Upload"),true,()->{}));
        Dialog d=host.sheet(body);
        io.execute(()->{
            String suggested=displayName(uri);
            host.runOnUiThread(()->{
                if (!closed && d.isShowing() && name.length()==0) name.setText(suggested);
            });
        });
        submit.setOnClickListener(v->{
            String path=child(p,name);
            if (path==null) return;
            d.dismiss();
            transfer(p,path,true,f->{ f.upload(path,uri); return null; });
        });
    }

    private void download(Pick p,Uri uri) {
        transfer(p,p.path,false,f->{
            // Finish reading before opening a user-selected destination for replacement.
            File tmp=File.createTempFile("download-", ".part",host.getCacheDir());
            try {
                try (OutputStream out=new FileOutputStream(tmp)) {
                    f.read(p.path,out,Long.MAX_VALUE);
                }
                if (!p.valid(host) || Thread.currentThread().isInterrupted()) throw new InterruptedIOException();
                try (InputStream in=new FileInputStream(tmp);
                     OutputStream out=host.getContentResolver().openOutputStream(uri,"wt")) {
                    if (out==null) throw new IOException(t("无法写入所选位置","Cannot write to this location."));
                    byte[] block=new byte[65536];
                    for (int n;(n=in.read(block))!=-1;){
                        if(p.preview()&&!p.valid(host))throw new InterruptedIOException();
                        out.write(block,0,n);
                    }
                }
            } finally { tmp.delete(); }
            return null;
        });
    }

    private void transfer(Pick p,String path,boolean write,Job<Void> job) {
        LinearLayout body=host.line(true);
        TextView title=host.text(body,write?t("正在上传","Uploading"):t("正在下载","Downloading"),22,host.ink,true);
        host.space(body,10);
        host.text(body,p.relay.label+"  ·  "+path,14,host.sub,false);
        Dialog dialog=host.sheet(body);
        dialog.setCanceledOnTouchOutside(false);
        run(p,job,unused->{
            dialog.dismiss();
            host.note(write?t("已上传","Uploaded"):t("已下载","Downloaded"));
            if (write) changed.run();
        },error->{
            if (dialog.isShowing()) {title.setText(error);title.setTextSize(16);title.setTextColor(host.red);}
            else host.note(error);
        });
    }

    private interface Job<T> { T run(MountFiles files) throws Exception; }
    private <T> void run(Pick p,Job<T> work,Consumer<T> ok,Consumer<String> failed) {
        io.execute(()->{
            try (MountFiles files=new MountFiles(host,p.relay,p.epoch)) {
                T value=work.run(files);
                host.runOnUiThread(()->{
                    if (closed) return;
                    if (p.valid(host)) ok.accept(value);
                    else failed.accept(t("登录已变更，请重试","Account changed. Try again."));
                });
            } catch (Exception e) {
                host.runOnUiThread(()->{if (!closed) failed.accept(host.error(e));});
            }
        });
    }

    static void code(EditText text) {
        text.setSingleLine(false);
        text.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_MULTI_LINE|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        text.setImeOptions(text.getImeOptions() | android.view.inputmethod.EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
                | android.view.inputmethod.EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        text.setTypeface(Typeface.MONOSPACE);
        text.setTextSize(15);
        text.setGravity(Gravity.TOP|Gravity.START);
        text.setHorizontallyScrolling(false);
    }

    final class Pane extends Dialog {
        final LinearLayout body=host.line(true), bar=host.line(false);
        final TextView title;
        Runnable exit=this::dismiss;
        Runnable cleanup=()->{};
        Pane(String name) {
            super(host,host.dark?android.R.style.Theme_Material_NoActionBar:android.R.style.Theme_Material_Light_NoActionBar);
            pane=this;
            if (AppLock.enabled(host)) getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
            getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
            body.setBackgroundColor(host.bg);
            host.add(body,bar);
            host.put(bar,host.icon("back",host.ink,t("返回","Back"),()->exit.run()),host.dp(48),host.dp(48),0);
            title=host.put(bar,host.trim(host.type(name,18,host.ink,true)),0,host.dp(56),1);
            title.setGravity(Gravity.CENTER_VERTICAL);
            int pad=host.dp(14);
            body.setPadding(pad,0,pad,pad);
            if (Build.VERSION.SDK_INT>=30) {
                getWindow().setDecorFitsSystemWindows(false);
                body.setOnApplyWindowInsetsListener((v,w)->{
                    android.graphics.Insets i=w.getInsets(WindowInsets.Type.systemBars()|WindowInsets.Type.displayCutout()|WindowInsets.Type.ime());
                    v.setPadding(i.left+pad,i.top,i.right+pad,i.bottom+pad);
                    return w;
                });
            }
            setContentView(body);
            setCanceledOnTouchOutside(false);
            setOnDismissListener(d->{if (pane==this) pane=null; cleanup.run();});
        }
        @Override public void onBackPressed() { exit.run(); }
        @Override public void show() {
            super.show();
            getWindow().setLayout(host.full,host.full);
            host.enter(body);
        }
    }

    /** Preview stays local, memory-only, and is dismissed when the Activity pauses. */
    void pausePreview(){
        Pane old=imagePreview;
        imagePreview=null;
        Future<?> task=imageTask;
        imageTask=null;
        if(task!=null)task.cancel(true);
        if(old!=null)old.dismiss();
    }

    void resetPreviewContext(){
        pausePreview();
        if(pending!=null&&pending.preview())pending=null;
    }

    private boolean canShow(Pane view,Pick p){
        return !closed&&imagePreview==view&&view.isShowing()
                &&host.canShowPreview(p.relay,p.epoch,p.previewContext);
    }

    void previewImage(Relay relay,String path){
        if(closed||pane!=null||relay==null)return;
        String expectedMime=ImagePreviewPolicy.mime(path);
        if(expectedMime.isEmpty())return;
        Pick p=new Pick(relay,path,DOWN,host.previewGeneration());
        if(!host.canShowPreview(relay,p.epoch,p.previewContext))return;
        Pane view=new Pane(basename(path));
        imagePreview=view;
        host.put(view.bar,host.button(t("下载","Download"),false,()->{
            if(!canShow(view,p)){pausePreview();return;}
            pausePreview();
            if(p.valid(host))pick(p);
        }),host.wrap,host.dp(46),0);
        TextView status=host.text(view.body,t("正在读取预览…","Loading preview…"),14,host.sub,false);
        status.setMaxLines(3);
        ImageView image=host.put(view.body,new ImageView(host),host.full,0,1);
        image.setScaleType(ImageView.ScaleType.FIT_CENTER);
        image.setContentDescription(basename(path));
        view.cleanup=()->{
            if(imagePreview==view){
                imagePreview=null;
                if(imageTask!=null){imageTask.cancel(true);imageTask=null;}
            }
            // Detach any displayed bitmap. The renderer may still own its last
            // frame, so release the reference instead of recycling in-use pixels.
            image.setImageDrawable(null);
        };
        view.show();
        imageTask=io.submit(()->{
            Bitmap decoded=null;
            try(MountFiles files=new MountFiles(host,p.relay,p.epoch)){
                ByteArrayOutputStream content=new ByteArrayOutputStream();
                files.read(path,content,ImagePreviewPolicy.MAX_BYTES,t("预览仅支持 8 MiB 以内的图像，请下载原文件",
                        "Preview supports images up to 8 MiB. Download the original."));
                byte[] bytes=content.toByteArray();
                BitmapFactory.Options info=new BitmapFactory.Options();
                info.inJustDecodeBounds=true;
                BitmapFactory.decodeByteArray(bytes,0,bytes.length,info);
                int sample=ImagePreviewPolicy.sample(expectedMime,info.outMimeType,info.outWidth,info.outHeight);
                if(sample==0)throw new IOException(t("图片格式不符或尺寸过大，请下载原文件","Unsupported or oversized image. Download the original."));
                if(Thread.currentThread().isInterrupted()||!p.valid(host))throw new InterruptedIOException();
                BitmapFactory.Options options=new BitmapFactory.Options();
                options.inSampleSize=sample;options.inPreferredConfig=Bitmap.Config.ARGB_8888;
                decoded=BitmapFactory.decodeByteArray(bytes,0,bytes.length,options);
                if(decoded==null||!ImagePreviewPolicy.decodedSize(decoded.getWidth(),decoded.getHeight()))
                    throw new IOException(t("无法解码图片，请下载原文件","Could not decode the image. Download the original."));
                if(Thread.currentThread().isInterrupted()||!p.valid(host))throw new InterruptedIOException();
                final Bitmap ready=decoded;
                host.runOnUiThread(()->{
                    if(!canShow(view,p)){
                        ready.recycle();return;
                    }
                    image.setImageBitmap(ready);
                    status.setText(info.outWidth+" × "+info.outHeight+(sample>1?t(" · 缩放预览"," · Scaled preview"):""));
                    status.announceForAccessibility(t("图片预览已加载","Image preview loaded"));
                });
                decoded=null; // ownership transferred to the UI closure
            }catch(Exception|OutOfMemoryError e){
                String error=e instanceof OutOfMemoryError?
                        t("预览内存不足，请下载原文件","Not enough memory for the preview. Download the original."):host.error(e);
                host.runOnUiThread(()->{
                    if(canShow(view,p)){
                        status.setText(error);status.setTextColor(host.red);
                    }
                });
            }finally{if(decoded!=null)decoded.recycle();}
        });
    }

    private void edit(Pick p,boolean create) {
        if (pane!=null) return;
        Pane view=new Pane(create?t("新建文本","New text"):basename(p.path));
        TextView save=host.put(view.bar,host.button(t("保存","Save"),false,()->{}),host.wrap,host.dp(46),0);
        host.space(view.body,8);
        TextView status=host.text(view.body,p.relay.label+"  ·  "+p.path,13,host.sub,false);
        status.setMaxLines(3);
        host.space(view.body,12);
        EditText name=host.input(t("文件名","File name"));
        if (create) {host.add(view.body,name);host.space(view.body,10);}
        EditText editor=host.put(view.body,host.input(create?t("文本","Text"):t("正在读取全文","Loading full file")),host.full,0,1);
        code(editor);
        String[] original={""};
        boolean[] saving={false};
        view.exit=()->{
            if (saving[0]) {host.note(t("正在保存","Saving"));return;}
            if (original[0].contentEquals(editor.getText()) && name.length()==0) {view.dismiss();return;}
            new AlertDialog.Builder(host).setMessage(t("放弃未保存的修改？","Discard unsaved changes?"))
                    .setNegativeButton(t("继续编辑","Keep editing"),null)
                    .setPositiveButton(t("放弃","Discard"),(d,id)->view.dismiss()).show();
        };
        save.setOnClickListener(v->{
            if (saving[0]) return;
            String path=create?child(p,name):p.path;
            if (path==null) return;
            String value=editor.getText().toString();
            if (!create && original[0].equals(value)) {view.dismiss();return;}
            saving[0]=true;save.setEnabled(false);editor.setEnabled(false);name.setEnabled(false);
            save.setText(t("保存中","Saving"));
            run(p,f->{ f.save(path,create?null:original[0],value);return true; },ok->{
                view.dismiss();host.note(t("已保存","Saved"));changed.run();
            },error->{
                saving[0]=false;save.setText(t("保存","Save"));
                save.setEnabled(true);editor.setEnabled(true);name.setEnabled(true);
                status.setTextColor(host.red);status.setText(error);
            });
        });
        view.show();
        if (create) return;
        save.setEnabled(false);editor.setEnabled(false);
        run(p,f->f.load(p.path),text->{
            if (!view.isShowing()) return;
            original[0]=text;
            editor.setText(text);editor.setHint(t("文本","Text"));editor.setEnabled(true);save.setEnabled(true);
        },error->{
            editor.setHint(null);status.setText(error);status.setTextColor(host.red);
        });
    }
}
