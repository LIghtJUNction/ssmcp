package app.ssmcp.relay;

import android.app.Dialog;
import android.graphics.Typeface;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.widget.*;
import java.util.function.Consumer;
import org.json.JSONException;
import org.json.JSONObject;

/** Draft a resource change. Only the relay's separate confirmation can apply it. */
final class AccessPanel {
    private final Main a;
    private final String path,mode;
    private final boolean directory,editable;
    private final Consumer<JSONObject> submit;
    private final Runnable details;
    private final LinearLayout content;
    private final Dialog dialog;

    static void open(Main a,JSONObject item,boolean editable,Consumer<JSONObject> submit,Runnable details){
        new AccessPanel(a,item,editable,submit,details);
    }

    private AccessPanel(Main a,JSONObject item,boolean editable,Consumer<JSONObject> submit,Runnable details){
        this.a=a;
        this.submit=submit;
        this.details=details;
        path=item.optString("path","");
        mode=item.optString("mode","");
        directory="directory".equals(item.optString("kind"));
        this.editable=editable && submit!=null && path.startsWith("/") && item.optBoolean("can_manage",false);
        LinearLayout root=a.line(true);
        String name=item.optString("name","");
        a.text(root,name.isEmpty()?"访问权限":name,23,a.ink,true).setAccessibilityHeading(true);
        if(!path.isEmpty()){
            a.space(root,7);
            a.text(root,path,14,a.sub,false).setTextIsSelectable(true);
        }
        a.space(root,18);
        content=a.add(root,a.line(true));
        home();
        dialog=a.sheet(root);
    }

    private void home(){
        content.removeAllViews();
        if(mode.matches("0?[0-7]{3}")){
            a.text(content,"当前可见权限   "+mode,14,a.sub,true);
            a.space(content,9);
            LinearLayout rights=a.add(content,a.line(false));
            String[] labels={"所有者","组成员","其他人"};
            for(int i=0;i<3;i++){
                LinearLayout group=a.put(rights,a.line(true),0,a.wrap,1);
                a.text(group,labels[i],13,a.sub,false);
                a.space(group,4);
                int bits=mode.charAt(mode.length()-3+i)-'0';
                String value=(bits==0?"无":"")+((bits&4)!=0?"读":"")+((bits&2)!=0?"写":"")
                        +((bits&1)!=0?(directory?"查找":"执行"):"");
                a.text(group,value,15,a.ink,true);
            }
            a.space(content,16);
        }
        if(editable){
            a.row(content,"link","共享给用户",null,a.ink,()->recipient(true));
            a.row(content,"shield","修改权限",null,a.ink,this::changeMode);
            a.row(content,"lock","撤销共享",null,a.red,()->recipient(false));
        }
        if(details!=null) a.row(content,"web","完整授权记录",null,a.sub,()->{
            dialog.dismiss();
            details.run();
        });
        if(content.getChildCount()==0)a.text(content,"中继未提供权限信息",14,a.sub,false);
    }

    private EditText form(String heading,String hint,boolean numeric){
        content.removeAllViews();
        LinearLayout header=a.add(content,a.line(false));
        a.put(header,a.icon("back",a.ink,"返回访问权限",()->{home();a.enter(content);}),
                a.dp(48),a.dp(48),0);
        a.put(header,a.type(heading,18,a.ink,true),0,a.wrap,1).setAccessibilityHeading(true);
        a.space(content,10);
        EditText input=a.add(content,a.input(hint));
        input.setInputType(numeric?InputType.TYPE_CLASS_NUMBER:
                InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        input.setImeOptions(EditorInfo.IME_ACTION_DONE);
        a.enter(content);
        return input;
    }

    private RadioGroup options(String label,String... choices){
        a.space(content,17);
        a.text(content,label,13,a.sub,true);
        a.space(content,7);
        RadioGroup group=a.add(content,new RadioGroup(a));
        group.setOrientation(LinearLayout.HORIZONTAL);
        group.setBackground(a.box(a.soft,15));
        a.pad(group,3,3);
        for(String value:choices){
            RadioButton choice=new RadioButton(a);
            choice.setId(View.generateViewId());
            choice.setButtonDrawable(null);
            choice.setText(value);
            choice.setTextSize(14);
            choice.setMinHeight(a.dp(48));
            choice.setGravity(Gravity.CENTER);
            a.pad(choice,2,6);
            choice.setTextColor(a.sub);
            choice.setBackground(null);
            choice.setOnCheckedChangeListener((v,selected)->{
                v.setTextColor(selected?a.ink:a.sub);
                v.setBackground(selected?a.box(a.panel,13):null);
            });
            group.addView(choice,new RadioGroup.LayoutParams(0,a.wrap,1));
        }
        group.check(group.getChildAt(0).getId());
        return group;
    }

    private void recipient(boolean grant){
        EditText input=form(grant?"共享给用户":"撤销共享","对方的连接名",false);
        RadioGroup access=grant?options("权限",directory?"读取与执行":"只读",directory?"读写与执行":"读写"):null;
        RadioGroup lifetime=grant?options("有效期","1 天","7 天","30 天","长期"):null;
        if(grant && directory){
            a.space(content,12);
            a.text(content,"共享包含子项。浏览目录需要执行权限，也可能允许执行其中的文件。",13,a.sub,false);
        }
        confirm(()->{
            String user=input.getText().toString().trim();
            if(!user.matches("[A-Za-z][A-Za-z0-9_-]{1,30}[A-Za-z0-9]")){
                input.setError("请输入 3–32 位连接名，以字母开头，以字母或数字结尾，可用 - 和 _");
                input.requestFocus();
                return;
            }
            try {
                JSONObject request=new JSONObject().put("kind",grant?"grant":"revoke")
                        .put("path",path).put("user",user);
                if(grant){
                    boolean write=access.getCheckedRadioButtonId()==access.getChildAt(1).getId();
                    String bits=(write?"rw":"r-")+(directory?"x":"-");
                    int index=lifetime.indexOfChild(lifetime.findViewById(lifetime.getCheckedRadioButtonId()));
                    int[] seconds={86400,604800,2592000,0};
                    request.put("permissions",bits).put("expires_in",seconds[index]);
                }
                send(request);
            } catch(JSONException invalid){a.note("无法生成共享请求");}
        });
    }

    private void changeMode(){
        // The listing shows projected rights, not necessarily the stored policy.
        EditText input=form("修改权限","新权限，例如 0750",true);
        input.setTypeface(Typeface.MONOSPACE);
        a.space(content,13);
        a.text(content,"三位数字依次对应所有者、组成员和其他人。读为 4，写为 2，"
                +(directory?"查找":"执行")+"为 1，按需相加。",14,a.sub,false);
        a.space(content,9);
        a.text(content,"组成员保持不变。组权限会限制已有共享，修改还会清除中继的只读标记。",14,a.sub,false);
        confirm(()->{
            String value=input.getText().toString();
            if(!value.matches("0?[0-7]{3}")){
                input.setError("请输入三位 0–7 的数字，可在前面加 0");
                input.requestFocus();
                return;
            }
            try {
                send(new JSONObject().put("kind","permissions").put("path",path)
                        .put("mode",value.length()==3?"0"+value:value));
            } catch(JSONException invalid){a.note("无法生成权限请求");}
        });
    }

    private void confirm(Runnable review){
        a.space(content,18);
        a.text(content,"下一步核对请求，批准后生效。",13,a.sub,false);
        a.space(content,11);
        a.add(content,a.button("下一步",true,review));
    }
    private void send(JSONObject request){
        if(!dialog.isShowing())return;
        dialog.dismiss();
        submit.accept(request);
    }
}
