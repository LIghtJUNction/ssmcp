package app.ssmcp.relay;

import android.app.*;
import android.content.*;
import android.content.ClipboardManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.text.*;
import android.text.format.DateFormat;
import android.view.*;
import android.widget.*;
import java.net.URI;
import java.util.Date;
import java.util.concurrent.*;
import java.util.function.Consumer;
import org.json.*;
import static app.ssmcp.relay.RelayAccount.action;

/** Server-owned account data stays in this sheet and is dropped when it is closed. */
final class RelayPanel {
    private static final ExecutorService IO=Executors.newFixedThreadPool(2);
    final Main a;
    final LinearLayout body;
    private final TextView heading,status;
    private final Dialog dialog;
    private final RelayAccount api;
    private final View back,refresh;
    private Runnable previous;
    private boolean busy;
    private JSONObject info;
    private String focus;
    private String section="";

    static void open(Main a,Relay relay){ new RelayPanel(a,relay,null); }
    static void device(Main a,Relay relay,String name){ new RelayPanel(a,relay,name); }
    static void copy(Main a,String name){
        if(name==null || name.trim().isEmpty())return;
        ClipboardManager clipboard=a.getSystemService(ClipboardManager.class);
        if(clipboard==null)return;
        clipboard.setPrimaryClip(ClipData.newPlainText("SSMCP",name));
        if(Build.VERSION.SDK_INT<33)a.note(a.lang("用户名已复制","Username copied"));
    }
    String t(String zh,String en){return a.lang(zh,en);}
    private RelayPanel(Main host,Relay relay,String name){
        a=host;api=new RelayAccount(relay);focus=name;
        LinearLayout root=a.line(true),bar=a.add(root,a.line(false));
        back=a.put(bar,a.icon("back",a.ink,t("返回","Back"),this::back),a.dp(46),a.dp(48),0);
        heading=a.put(bar,a.trim(a.type(t("中继账户","Relay account"),22,a.ink,true)),0,a.wrap,1);
        heading.setAccessibilityHeading(true);
        refresh=a.put(bar,a.icon("refresh",a.blue,t("刷新","Refresh"),this::load),a.dp(48),a.dp(48),0);
        a.trim(a.text(root,relay.origin,13,a.sub,false));
        a.space(root,10);
        status=a.text(root,"",14,a.sub,false);
        status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        body=a.add(root,a.line(true));
        dialog=a.sheet(root);
        if(Build.VERSION.SDK_INT>=33)dialog.getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,this::back);
        else dialog.setOnKeyListener((ignored,key,event)->{
            if(key!=KeyEvent.KEYCODE_BACK)return false;
            if(event.getAction()==KeyEvent.ACTION_UP)back();
            return true;
        });
        load();
    }
    private void back(){
        if(previous==null || busy)dialog.dismiss();else previous.run();
    }
    void page(String title,Runnable parent,boolean allowRefresh){
        previous=parent;
        heading.setText(title);
        back.setVisibility(parent==null?View.GONE:View.VISIBLE);
        refresh.setVisibility(allowRefresh?View.VISIBLE:View.GONE);
        body.removeAllViews();
        status.setVisibility(View.GONE);
        body.post(()->{
            if(!dialog.isShowing())return;
            ViewParent p=body.getParent();
            while(p instanceof View && !(p instanceof ScrollView))p=p.getParent();
            if(p instanceof ScrollView)((ScrollView)p).scrollTo(0,0);
        });
        a.enter(body);
    }
    void describe(String s){
        a.space(body,8);a.text(body,s,14,a.sub,false);
    }
    void button(String label,boolean primary,Runnable callback){
        a.space(body,15);a.add(body,a.button(label,primary,()->{if(!busy)callback.run();}));
    }
    private void message(String s,boolean error){
        status.setVisibility(View.VISIBLE);status.setTextColor(error?a.red:a.sub);status.setText(s);
    }
    private boolean active(){return dialog.isShowing()&&!a.isDestroyed()&&!a.isFinishing()&&api.current();}
    private String error(Exception ex){
        if(ex instanceof RelayAccount.Failure){
            RelayAccount.Failure f=(RelayAccount.Failure)ex;
            switch(f.reason){
                case "account_consent_required":
                case "no_grant":return t("请重新登录并允许管理此中继","Sign in again and allow relay management");
                case "name_taken":return t("此用户名已被使用","That username is taken");
                case "rename_limit":return t("已达到此中继的改名次数上限","Rename limit reached");
                case "invalid_username":case "invalid_name":return t("用户名不符合中继规则","Username does not match the relay policy");
                case "sold_out":return t("该流量包已售罄","This traffic package is sold out");
            }
            switch(f.status){
                case 400:case 422:return t("请核对输入和中继规则","Check your input and relay policy");
                case 401:return t("请重新登录并允许管理账户。原有的审批授权不会自动扩大。","Sign in again to allow account management. Earlier grants only cover approvals.");
                case 403:return t("当前授权不允许此操作","Your grant does not allow this action");
                case 404:case 405:case 501:return t("此中继尚未提供该接口","This relay does not provide this operation");
                case 409:case 410:return t("记录已变化或已过期，请刷新","Record changed or expired. Refresh to continue");
                case 429:return t("请求过于频繁，请稍后再试","Please try again later");
            }
        }
        return t("未收到中继确认，请先刷新核对结果","No confirmation from the relay. Refresh to check the result");
    }
    private void send(JSONObject body,Consumer<JSONObject> done){
        if(!active() || busy)return;
        busy=true; refresh.setEnabled(false);
        message(body==null?t("正在核对账户…","Checking account…"):t("正在提交…","Submitting…"),false);
        IO.execute(()->{
            try{
                JSONObject result=api.request(body);
                a.runOnUiThread(()->{
                    busy=false;refresh.setEnabled(true);
                    if(!active())return;
                    status.setVisibility(View.GONE);
                    done.accept(result);
                });
            }catch(Exception e){
                a.runOnUiThread(()->{
                    busy=false;refresh.setEnabled(true);
                    if(!active())return;
                    message(error(e),true);
                    if(body==null && info==null){
                        this.body.removeAllViews();
                        if(e instanceof RelayAccount.Failure && (((RelayAccount.Failure)e).status==401 ||
                                ((RelayAccount.Failure)e).status==403)){
                            button(t("重新登录","Sign in again"),true,()->{dialog.dismiss();a.reconnect(api.relay);});
                        }else button(t("重试","Retry"),false,this::load);
                    }
                });
            }
        });
    }
    private void load(){
        send(null,result->{
            info=result;
            if(focus!=null){
                String name=focus;focus=null;
                section="devices";
                JSONArray devices=info.optJSONArray("devices");
                if(devices!=null)for(int i=0;i<devices.length();i++){
                    JSONObject d=devices.optJSONObject(i);
                    if(d!=null && name.equals(d.optString("name"))){device(d);return;}
                }
            }
            if(section.equals("traffic") && info.optJSONObject("traffic")!=null)traffic();
            else if(section.equals("users") && info.optBoolean("admin") && info.optJSONArray("users")!=null)users();
            else if(section.equals("devices") && hasConnections())connections();
            else home();
        });
    }
    void change(JSONObject data,String result){
        send(data,response->{a.note(result);load();});
    }
    void confirm(String title,String description,String accept,Runnable action){
        if(!active() || busy || a.gate.blocked())return;
        LinearLayout content=a.line(true);
        a.text(content,title,21,a.ink,true);a.space(content,12);
        a.text(content,api.relay.origin,13,a.sub,false);a.space(content,9);
        a.text(content,description,16,a.ink,false);a.space(content,20);
        Dialog d=a.sheet(content);
        a.add(content,a.button(accept,true,()->{d.dismiss();if(active()&&!busy)action.run();}));
        a.space(content,8);a.add(content,a.button(t("取消","Cancel"),false,d::dismiss));
    }
    private void web(URI uri){
        if(!active() || a.gate.blocked())return;
        Intent intent=new Intent(Intent.ACTION_VIEW,Uri.parse(uri.toASCIIString())).addCategory(Intent.CATEGORY_BROWSABLE);
        Bundle options=new Bundle();options.putBinder("android.support.customtabs.extra.SESSION",null);
        intent.putExtras(options);intent.putExtra("android.support.customtabs.extra.TOOLBAR_COLOR",a.bg);
        try{a.startActivity(intent);}catch(ActivityNotFoundException|SecurityException unavailable){
            a.note(t("没有可用的浏览器","No browser is available"));
        }
    }
    private void legacy(String path,String label){
        a.row(body,"web",label,t("在中继网站打开","Open on relay website"),a.sub,
                ()->web(URI.create(api.relay.origin+path)));
    }
    private boolean hasConnections(){
        return info.optJSONArray("sessions")!=null||info.optJSONArray("devices")!=null;
    }
    void home(){
        section="";
        page(t("中继账户","Relay account"),null,true);
        String username=info.optString("account","");
        if(!username.isEmpty()){
            LinearLayout account=a.add(body,a.line(false));account.setMinimumHeight(a.dp(50));
            a.put(account,a.trim(a.type(username,20,a.ink,true)),0,a.wrap,1);
            a.put(account,a.type(t("复制","Copy"),15,a.blue,true),a.wrap,a.wrap,0);
            a.hit(account,0,12,()->copy(a,username));
        }
        boolean admin=info.optBoolean("admin");
        String announcement=info.optString("announcement","");
        if(!announcement.isEmpty()){
            a.section(body,t("服务器公告","Server announcement"));
            a.text(body,announcement,16,a.ink,false).setTextIsSelectable(true);
            a.space(body,14);
        }
        if(info.optBoolean("can_rename"))
            a.row(body,"doc",t("修改用户名","Change username"),null,a.sub,this::rename);
        JSONObject quota=info.optJSONObject("traffic");
        if(quota!=null)a.row(body,"chart",t("流量与订单","Traffic & orders"),TrafficPanel.summary(a,quota),a.blue,this::traffic);
        if(hasConnections())a.row(body,"pc",t("设备与会话","Devices & sessions"),null,a.blue,this::connections);
        if(admin){
            a.section(body,t("管理员","Administrator"));
            if(info.optJSONArray("users")!=null)a.row(body,"shield",t("用户管理","Users"),null,a.ink,this::users);
            if(info.optBoolean("can_announce",true))a.row(body,"bell",t("编辑服务器公告","Edit server announcement"),null,a.ink,this::notice);
        }
        if(!info.has("admin") && !info.has("can_rename") && quota==null && !hasConnections()){
            describe(t("此版本的中继仅提供审批接口。","This relay version only supports approvals in the app."));
            if(api.worker)legacy("/account/admin",t("中继管理","Relay administration"));
            else if(!api.hosted){
                legacy("/account/settings",t("个人设置","Account settings"));
                legacy("/account/traffic",t("流量与订单","Traffic & orders"));
            }
        }
    }
    private void rename(){
        page(t("修改用户名","Change username"),this::home,false);
        JSONObject policy=info.optJSONObject("username_policy");
        String rules=policy==null?info.optString("username_policy",""):policy.optString("description","");
        if(!rules.isEmpty())describe(rules);
        int min=policy==null?1:Math.max(1,policy.optInt("min",1));
        int max=policy==null?128:Math.min(256,policy.optInt("max",128));
        if(rules.isEmpty() && policy!=null){
            describe(min+" – "+max+"  ·  "+t("字母开头，仅限英文字母、数字、短横线和下划线，末尾为字母或数字。","Start with a letter. Use letters, digits, hyphens and underscores. End with a letter or digit."));
            if(policy.optInt("monthly_limit")==1)describe(t("首次设置后，每个自然月可改一次。","After initial setup you can rename once per calendar month."));
        }
        String old=info.optString("account","");
        a.space(body,16);
        EditText name=a.add(body,a.input(t("用户名","Username")));
        name.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        name.setFilters(new InputFilter[]{new InputFilter.LengthFilter(Math.max(max,1))});
        name.setText(old);name.selectAll();
        button(t("继续","Continue"),true,()->{
            String value=name.getText().toString().trim();
            if(value.equals(old)){home();return;}
            if(value.length()<min || value.length()>max){
                name.setError(t("请核对用户名长度","Check username length"));return;
            }
            String save=t("保存用户名","Save username");
            confirm(save,old+"  →  "+value+"\n\n"+t("发布新设备时请使用更新后的连接名。","Use the new connection name when publishing a device."),
                    save,()->change(action("rename","username",value),t("用户名已更新","Username updated")));
        });
    }
    private void notice(){
        page(t("服务器公告","Server announcement"),this::home,false);
        describe(t("所有用户可见。清空后保存可撤下公告。","Visible to all users. Save an empty message to remove it."));
        a.space(body,16);
        EditText message=a.add(body,a.input(t("公告内容","Announcement")));
        message.setSingleLine(false);message.setMinLines(4);message.setMaxLines(10);
        message.setGravity(Gravity.TOP|Gravity.START);
        message.setFilters(new InputFilter[]{new InputFilter.LengthFilter(2048)});
        message.setText(info.optString("announcement",""));
        button(t("预览","Preview"),true,()->{
            String value=message.getText().toString().trim();
            String title=value.isEmpty()?t("撤下服务器公告","Remove announcement"):t("发布服务器公告","Publish announcement");
            confirm(title,value.isEmpty()?t("所有用户将不再看到这条公告。","This announcement will disappear for all users."):value,
                    t("确认","Confirm"),()->change(action("announcement","text",value),t("公告已更新","Announcement updated")));
        });
    }
    private static String label(JSONObject o){return o.optString("name",o.optString("id",""));}
    private void list(JSONArray items,Consumer<JSONObject> render,int offset){
        int end=Math.min(items.length(),offset+50);
        for(int i=offset;i<end;i++){
            JSONObject o=items.optJSONObject(i);
            if(o!=null)render.accept(o);
        }
        if(end<items.length()){
            TextView more=a.add(body,a.button(t("显示更多","Show more"),false,()->{}));
            more.setOnClickListener(v->{body.removeView(v);list(items,render,end);});
        }
    }
    private void users(){
        section="users";
        page(t("用户管理","Users"),this::home,true);
        JSONArray accounts=info.optJSONArray("users");
        if(accounts==null || accounts.length()==0){describe(t("暂无用户","No users"));return;}
        if(info.optInt("users_total")>accounts.length())describe(t("已显示 ","Showing ")+accounts.length()+" / "+info.optInt("users_total"));
        list(accounts,u->{
            String state=u.optBoolean("banned")?t("已封禁","Blocked"):u.optBoolean("admin")?t("管理员","Administrator"):t("正常","Active");
            a.row(body,"shield",label(u),state+" · "+u.optString("id"),u.optBoolean("banned")?a.red:a.sub,()->user(u));
        },0);
    }
    private void user(JSONObject user){
        page(t("用户详情","User details"),this::users,false);
        String id=user.optString("id","");
        String name=label(user);
        a.text(body,name,21,a.ink,true).setTextIsSelectable(true);
        describe(id);
        if(id.isEmpty())return;
        if(!user.isNull("remaining_bytes"))describe(t("本月剩余 ","Remaining this month · ")+
                TrafficPanel.bytes(user.optLong("remaining_bytes")));
        if(user.optBoolean("can_quota")){
            a.section(body,t("设置本月剩余字节数","Set bytes remaining this month"));
            EditText bytes=a.add(body,a.input(t("剩余字节","Bytes remaining")));
            bytes.setInputType(InputType.TYPE_CLASS_NUMBER);
            bytes.setFilters(new InputFilter[]{new InputFilter.LengthFilter(19)});
            if(!user.isNull("remaining_bytes"))bytes.setText(user.optString("remaining_bytes"));
            button(t("更新额度","Update quota"),false,()->{
                long amount;
                try{amount=Long.parseLong(bytes.getText().toString());if(amount<0)throw new NumberFormatException();}
                catch(NumberFormatException e){bytes.setError(t("请输入非负整数","Enter a non-negative integer"));return;}
                confirm(t("更新剩余额度","Update remaining quota"),name+" · "+id+"\n"+amount+" B",
                        t("更新","Update"),()->change(action("quota","subject",id,"bytes",amount),t("额度已更新","Quota updated")));
            });
        }
        if(user.optBoolean("can_ban") && !user.optBoolean("admin")){
            boolean block=!user.optBoolean("banned");
            String title=block?t("封禁账户","Block user"):t("解除封禁","Unblock user");
            a.space(body,12);
            a.row(body,"lock",title,null,block?a.red:a.blue,()->confirm(title,name+" · "+id+"\n"+
                    (block?t("此用户将无法继续访问中继。","This user will lose relay access."):t("恢复此用户的中继访问权限。","Restore relay access for this user.")),
                    title,()->change(action("ban","subject",id,"banned",block),t("用户状态已更新","User status updated"))));
        }
    }
    private String online(JSONObject device){
        return device.optBoolean("online",true)?t("在线","Online"):t("离线","Offline");
    }
    private void connections(){
        section="devices";
        page(t("设备与会话","Devices & sessions"),this::home,true);
        JSONArray devices=info.optJSONArray("devices"),sessions=info.optJSONArray("sessions");
        if(devices!=null){
            a.section(body,t("设备","Devices")+" · "+devices.length());
            if(devices.length()==0)describe(t("暂无设备","No devices"));
            list(devices,d->a.row(body,"pc",label(d),online(d),a.blue,()->device(d)),0);
        }
        if(sessions!=null){
            a.section(body,t("会话","Sessions")+" · "+sessions.length());
            if(sessions.length()==0)describe(t("暂无会话","No sessions"));
            if(info.optInt("sessions_total")>sessions.length())
                describe(t("已显示 ","Showing ")+sessions.length()+" / "+info.optInt("sessions_total"));
            list(sessions,s->{
                long expiry=s.optLong("expires_at");
                String detail=s.optBoolean("current")?t("当前会话","Current session"):"";
                if(expiry>0 && expiry<=253402300799L){
                    Date date=new Date(expiry*1000L);
                    detail+=(detail.isEmpty()?"":" · ")+t("到期 ","Expires ")+DateFormat.getDateFormat(a).format(date)+" "+DateFormat.getTimeFormat(a).format(date);
                }
                String id=s.optString("id","");
                String title=t("撤销会话","Revoke session");
                boolean revoke=!id.isEmpty() && s.optBoolean("can_revoke");
                String warning="refresh".equals(s.optString("kind"))?
                        t("撤销后此会话不能再续期。此前签发的 MCP 访问权限最多仍可使用 60 分钟。","This session can no longer renew. Existing MCP access can last up to 60 minutes."):
                        t("此客户端需要重新连接。","This client will have to reconnect.");
                a.row(body,"key",label(s),detail,a.sub,revoke?()->confirm(title,label(s)+"\n"+warning,title,
                        ()->change(action("revoke","id",id),t("会话已撤销","Session revoked"))):null);
            },0);
        }
    }
    private void device(JSONObject d){
        section="devices";
        page(label(d),this::connections,false);
        describe(online(d));
        boolean enabled=d.optBoolean("online",true)&&!d.optString("id","").isEmpty();
        boolean restart=enabled&&d.optBoolean("can_restart"),stop=enabled&&d.optBoolean("can_stop");
        if(!restart&&!stop){describe(t("此设备未开放远程进程控制。","Remote process controls are unavailable for this device."));return;}
        a.section(body,t("SSMCP 后台进程","SSMCP service"));
        if(restart)a.row(body,"refresh",t("重启","Restart"),null,a.blue,()->operate(d,true));
        if(stop)a.row(body,"lock",t("关闭","Stop"),null,a.red,()->operate(d,false));
    }
    private void operate(JSONObject d,boolean restart){
        String title=restart?t("重启 SSMCP","Restart SSMCP"):t("关闭 SSMCP","Stop SSMCP");
        String warning=restart?t("此设备的挂载将短暂断开。","This will temporarily disconnect the device’s mounts."):
                t("所有挂载都会断开。可能需要在设备上手动启动服务才能重新连接。","All mounts will disconnect. You may need to start the service locally to reconnect.");
        confirm(title,label(d)+"\n\n"+warning,title,()->change(action(restart?"restart":"stop","id",d.optString("id")),
                t("中继已接受请求","Request accepted by relay")));
    }

    void traffic(){
        section="traffic";
        new TrafficPanel(this,info.optJSONObject("traffic")).show();
    }
    void order(JSONObject data){
        send(data,response->{
            String target=response.optString("checkout_url","");
            if(!target.isEmpty()){
                URI checkout=api.checkout(target);
                if(checkout==null){message(t("无法验证结账地址，请核对订单","Check the order. Invalid checkout address"),true);return;}
                confirm(t("继续结账","Continue to checkout"),t("请在付款页核对订单和最终金额。","Review the order and final total on the payment page.")+
                        "\n\n"+checkout.getHost(),t("打开付款页","Open checkout"),()->web(checkout));
            }else a.note(t("已收到中继确认，请查看订单","Confirmed by relay. Check your orders"));
            load();
        });
    }
}
