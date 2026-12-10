package app.ssmcp.relay;

import android.app.*;
import android.content.*;
import android.content.pm.PackageManager;
import android.graphics.*;
import android.net.Uri;
import android.os.*;
import android.text.*;
import android.view.*;
import android.view.inputmethod.*;
import android.widget.*;
import org.json.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.function.Consumer;

/** Each navigation change invalidates any earlier asynchronous render. */
public final class Main extends Surface {
    private static final ExecutorService IO=Executors.newFixedThreadPool(4);
    private LinearLayout root,page,bar,nav;
    private ScrollView scroll;
    private Relay current;
    private Login login;
    private TextView retrySignIn;
    private boolean awaitingBrowser;
    private int generation,tab;
    private String location="",resourceName="";
    private boolean adding,busy,visible;
    private String mode="home";
    private JSONObject profile=new JSONObject();
    private final Handler clock=new Handler(Looper.getMainLooper());
    private int approvals;
    private boolean managed;
    private final Runnable refreshInbox=()->{if(visible && mode.equals("home") && tab==2 && !busy)reloadInbox();};
    private LinearLayout queue;
    private interface Load<T>{T load() throws Exception;}
    private <T> void run(Load<T> job,Consumer<T> done,Consumer<Exception> fail){
        final int ticket=generation;
        IO.execute(()->{
            try{
                T t=job.load();
                runOnUiThread(()->{if(ticket==generation && !isDestroyed())done.accept(t);});
            }catch(Exception e){
                runOnUiThread(()->{if(ticket==generation && !isDestroyed())fail.accept(e);});
            }
        });
    }
    @Override public void onCreate(Bundle state){
        super.onCreate(state);
        if(Build.VERSION.SDK_INT>=33) getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,this::goBack);
        if(Build.VERSION.SDK_INT>=29){
            getWindow().setStatusBarContrastEnforced(false);
            getWindow().setNavigationBarContrastEnforced(false);
        }
        root=line(true);root.setBackgroundColor(bg);
        if(Build.VERSION.SDK_INT>=30)getWindow().setDecorFitsSystemWindows(false);
        else getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE|View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                |(dark?0:View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR|View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR));
        root.setOnApplyWindowInsetsListener((v,in)->{
            if(Build.VERSION.SDK_INT>=30){
                Insets i=in.getInsets(WindowInsets.Type.systemBars()|WindowInsets.Type.displayCutout()|WindowInsets.Type.ime());
                v.setPadding(i.left,i.top,i.right,i.bottom);
            }else v.setPadding(0,in.getSystemWindowInsetTop(),0,0);
            return in;
        });
        setContentView(root);
        String id=getSharedPreferences("relays",0).getString("current","");
        current=Relay.find(this,id);
        List<Relay> all=Relay.all(this);
        if(current==null&&!all.isEmpty())current=all.get(0);
        if(state!=null && current!=null){
            tab=state.getInt("tab");mode=state.getString("mode","home");
            location=state.getString("location","");resourceName=state.getString("name","");
        }
        if(current==null)connect(getSharedPreferences("relays",0).getString("pending",""),false);else show();
    }
    @Override protected void onSaveInstanceState(Bundle state){
        super.onSaveInstanceState(state);
        state.putString("mode",adding?"home":mode);state.putString("location",location);
        state.putString("name",resourceName);state.putInt("tab",tab);
    }
    @Override protected void onResume(){
        super.onResume();
        visible=true;
        if(awaitingBrowser && retrySignIn!=null)retrySignIn.setVisibility(View.VISIBLE);
        if(queue!=null && !busy)reloadInbox();
    }
    @Override protected void onPause(){
        visible=false;clock.removeCallbacks(refreshInbox);super.onPause();
    }
    @Override protected void onDestroy(){
        reset();super.onDestroy();
    }
    private void reset(){
        generation++;busy=false;queue=null;awaitingBrowser=false;retrySignIn=null;
        clock.removeCallbacks(refreshInbox);
        if(login!=null)login.close();login=null;
        getSystemService(InputMethodManager.class).hideSoftInputFromWindow(root.getWindowToken(),0);
        root.removeAllViews();
    }
    private void layout(){
        reset();
        bar=add(root,line(false));bar.setMinimumHeight(dp(64));pad(bar,12,4);
        scroll=put(root,new ScrollView(this),full,0,1);
        scroll.setFillViewport(true);
        page=line(true);page.setPadding(dp(24),dp(6),dp(24),dp(24));
        scroll.addView(page,new ScrollView.LayoutParams(full,wrap));
    }
    @Override public void onBackPressed(){goBack();}
    private void goBack(){
        if(adding){
            if(busy){connect(pendingUrl,byToken);return;}
            if(current==null){finish();return;}
            show();return;
        }
        if("list".equals(mode)||"file".equals(mode)){
            int pos=location.lastIndexOf('/');
            String prev=pos<=0?"/":location.substring(0,pos);
            if(location.equals("/") || (tab==0&&prev.equals("/_hosts")))home(tab);
            else browse(prev);
        }else if(!"home".equals(mode))home(tab);
        else if(tab!=0)home(0);
        else finish();
    }
    private String pendingUrl="";
    private boolean byToken;
    private void connect(String url,boolean token){
        layout();adding=true;pendingUrl=url;byToken=token;
        if(current!=null)put(bar,icon("back",ink,"返回",this::onBackPressed),dp(48),dp(48),0);
        else space(bar,12);
        if(token){
            put(bar,new Mark(false),dp(27),dp(27),0);
            space(bar,10);
        }
        TextView word=type("SSMCP",18,ink,true);
        word.setLetterSpacing(.02f);
        put(bar,word,wrap,wrap,0);
        if(!token){
            fill(page);
            put(page,new Mark(false),full,dp(102),0);
            space(page,52);
        }else space(page,32);
        title(page,current==null?"连接中继":"添加中继");
        space(page,10);
        text(page,token?"使用这个中继签发的 MCP 访问令牌。":"输入中继地址，在浏览器中登录。",15,sub,false);
        space(page,26);
        EditText address=add(page,input("relay.example.com"));
        address.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_VARIATION_URI|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        address.setContentDescription("中继地址");
        address.setText(url);address.setSelection(url.length());
        EditText secret=input("MCP 访问令牌");
        secret.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_VARIATION_PASSWORD);
        secret.setContentDescription("MCP 访问令牌");
        if(token){space(page,12);add(page,secret);}
        TextView err=text(page,"",14,red,false);
        err.setVisibility(View.GONE);err.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        space(page,16);
        Runnable start=()->{
            if(busy || !address.isAttachedToWindow())return;
            try {
                String typed=address.getText().toString().trim();
                if(typed.isEmpty()){address.requestFocus();throw new java.io.IOException("请填写中继地址");}
                Relay draft=Relay.draft(this,typed,"");
                String value=secret.getText().toString().trim();
                if(token&&!value.matches("[!-~]+")){secret.requestFocus();throw new java.io.IOException("请填写有效的访问令牌");}
                authenticate(draft,token?value:null);
            }catch(Exception ex){err.setVisibility(View.VISIBLE);err.setText(error(ex));}
        };
        TextView signIn=add(page,button(token?"连接":"登录",true,start));
        signIn.setTextColor(bg);
        hit(signIn,ink,28,start);
        (token?secret:address).setImeOptions(EditorInfo.IME_ACTION_GO);
        (token?secret:address).setOnEditorActionListener((v,id,ev)->{if(id!=EditorInfo.IME_ACTION_GO && (ev==null || ev.getKeyCode()!=KeyEvent.KEYCODE_ENTER))return false;
            if(ev==null||ev.getAction()==KeyEvent.ACTION_DOWN)start.run();
            return true;});
        space(page,6);
        TextView alternative=add(page,button(token?"返回浏览器登录":"使用访问令牌",false,()->connect(address.getText().toString(),!token)));
        hit(alternative,0,26,()->connect(address.getText().toString(),!token));
        if(token)alternative.setTextSize(14);else {alternative.setTextColor(sub);alternative.setTextSize(14);}
        fill(page);space(page,22);
        enter(page);
    }
    private void browser(String url){
        try{startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE));}
        catch(ActivityNotFoundException ex){note("未找到可用的浏览器");if(login!=null)login.close();}
    }
    private void signInTab(Login attempt,String url){
        if(attempt!=login || isDestroyed() || isFinishing())return;
        // A Custom Tab shares the browser login and stays in our task. Other
        // browsers can handle the same https intent as a regular navigation.
        Intent intent=new Intent(Intent.ACTION_VIEW,Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE);
        Bundle extras=new Bundle();
        extras.putBinder("android.support.customtabs.extra.SESSION",null);
        intent.putExtras(extras);
        try{awaitingBrowser=true;startActivity(intent);}
        catch(ActivityNotFoundException e){failedLoginTab();}
    }
    private void failedLoginTab(){
        connect(pendingUrl,false);
        note("未找到可用的浏览器");
    }
    private void receivedCallback(Login attempt){
        if(attempt!=login || isDestroyed() || isFinishing())return;
        awaitingBrowser=false;
        retrySignIn.setVisibility(View.GONE);
        // Navigation only. No callback query or credential leaves the socket.
        if(!visible)startActivity(new Intent(this,Main.class)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP|Intent.FLAG_ACTIVITY_SINGLE_TOP));
    }
    private void authenticate(Relay draft,String token){
        layout();adding=true;busy=true;pendingUrl=draft.endpoint;
        put(bar,icon("back",ink,"取消",this::onBackPressed),dp(48),dp(48),0);
        fill(page);put(page,new Mark(true),full,dp(86),0);space(page,26);
        title(page,token==null?"等待登录":"正在连接");
        space(page,10);text(page,draft.origin,16,sub,false);space(page,24);
        final Login auth=login=new Login(draft.endpoint);
        if(token==null){
            if(current==null)getSharedPreferences("relays",0).edit().putString("pending",draft.endpoint).apply();
            retrySignIn=add(page,button("重新登录",true,()->{
                if(auth==login && awaitingBrowser)authenticate(draft,null);
            }));
            retrySignIn.setVisibility(View.GONE);
        }
        add(page,button("取消",false,()->connect(draft.endpoint,token!=null)));fill(page);
        run(()->{
            JSONObject g;
            if(token==null)g=auth.signIn(url->runOnUiThread(()->signInTab(auth,url)),
                    ()->runOnUiThread(()->receivedCallback(auth)));
            else g=tokenGrant(draft,token);
            try(Mcp session=new Mcp(draft.endpoint,g.getString("access_token"))){
                String server=session.initialize().getJSONObject("serverInfo").optString("name");
                if("ssmcpd".equals(server)&&!g.has("issuer"))g.put("kind","worker");
            }
            return g;
        },g->{
            busy=false;
            run(()->{draft.store(g);return draft;},this::choose,ex->failedLogin(draft,token!=null,ex));
        },ex->failedLogin(draft,token!=null,ex));
    }
    private JSONObject tokenGrant(Relay r,String token) throws Exception {
        return new JSONObject().put("access_token",token);
    }
    private void failedLogin(Relay draft,boolean token,Exception ex){
        connect(draft.endpoint,token);
        TextView reason=type(error(ex),14,red,false);pad(reason,0,10);
        page.addView(reason,Math.max(0,page.getChildCount()-4));
        reason.announceForAccessibility(reason.getText());
    }
    private void choose(Relay r){
        current=r;approvals=0;managed=false;profile=new JSONObject();
        if(r==null)connect("",false);
        else{
            getSharedPreferences("relays",0).edit().remove("pending").apply();
            r.select();home(0);
        }
    }
    private void home(int index){tab=index;mode="home";location="";show();}
    private void browse(String path){mode="list";location=path;show();}
    private void file(String path){mode="file";location=path;show();}
    private void show(){
        layout();adding=false;
        boolean top="home".equals(mode);
        if(top){
            LinearLayout selector=put(bar,line(false),0,dp(48),1);
            pad(selector,10,0);
            put(selector,new Mark(false),dp(26),dp(26),0);space(selector,10);
            TextView name=trim(type(current.label,17,ink,true));
            name.setMaxWidth(dp(198));put(selector,name,wrap,wrap,0);
            put(selector,new Symbol("down",sub),dp(29),dp(24),0);
            hit(selector,0,18,this::switcher);
        }else{
            put(bar,icon("back",ink,"返回",this::onBackPressed),dp(48),dp(48),0);
            put(bar,trim(type(current.label,15,sub,true)),0,wrap,1);
        }
        put(bar,icon("refresh",ink,"刷新",this::show),dp(48),dp(48),0);
        put(bar,icon("menu",ink,"中继设置",this::settings),dp(48),dp(48),0);
        nav=add(root,line(false));
        navigation();
        space(page,16);
        String heading=top?new String[]{"设备","资源","授权"}[tab]:
                "resource".equals(mode)?resourceName:"tools".equals(mode)?"可用工具":
                "/".equals(location)?"挂载目录":location.substring(location.lastIndexOf('/')+1);
        TextView header=title(page,heading);
        header.setMaxLines(3);header.setEllipsize(TextUtils.TruncateAt.END);
        if(!top && !"tools".equals(mode)){
            space(page,8);TextView path=text(page,location,13,sub,false);
            path.setTextIsSelectable(true);path.setMaxLines(4);
        }
        space(page,16);
        LinearLayout body=add(page,line(true));
        space(body,24);put(body,new Mark(true),full,dp(42),0);space(body,14);
        text(body,"正在同步",14,sub,false).setGravity(Gravity.CENTER);
        busy=true;
        final Relay relay=current;
        final int index=tab;
        final String screen=mode,at=location;
        run(()->load(relay,index,screen,at),snapshot->{
            busy=false;body.removeAllViews();
            profile=snapshot.grant;managed=Relay.managed(profile);
            if(!managed&&approvals!=0){approvals=0;navigation();}
            if("home".equals(screen)&&index==2)authorization(body);
            else if("home".equals(screen)&&index==1)resources(body,snapshot);
            else if("tools".equals(screen))tools(body,snapshot.items);
            else if(snapshot.preview!=null)preview(body,snapshot.preview);
            else entries(body,snapshot,"home".equals(screen));
            if(managed && top && index!=2) {
                run(relay::inbox,box->{
                    int count=0;
                    JSONArray approvalsList=box.optJSONArray("requests");
                    if(approvalsList!=null)for(int i=0;i<approvalsList.length();i++)
                        if(Review.valid(approvalsList.optJSONObject(i)))count++;
                    approvals=count;navigation();
                },ignored->{approvals=0;navigation();});
            }
            enter(body);
        },e->{busy=false;failure(body,e);});
    }
    private void navigation(){
        nav.removeAllViews();pad(nav,12,9);
        String[] names={"设备","资源","授权"},icons={"pc","folder","shield"};
        for(int i=0;i<3;i++){
            final int n=i;int c=tab==i?blue:sub;
            LinearLayout tile=put(nav,line(true),0,wrap,1);tile.setGravity(Gravity.CENTER);
            Symbol g=put(tile,new Symbol(icons[i],c),dp(62),dp(34),0);
            if(tab==i)g.setBackground(box(tint,20));
            space(tile,4);put(tile,type(names[i]+(i==2&&approvals>0?" · "+approvals:""),12,c,true),wrap,wrap,0);
            tile.setMinimumHeight(dp(56));tile.setSelected(tab==i);
            hit(tile,0,20,()->home(n));
        }
    }
    private static final class Snapshot {
        JSONObject grant,info;
        JSONArray items,tools;
        String preview;
        boolean single,shell;
    }
    private Snapshot load(Relay relay,int index,String screen,String at) throws Exception {
        Snapshot result=new Snapshot();
        result.grant=relay.grant();
        if("home".equals(screen)&&index==2)return result;
        try(Mcp client=new Mcp(relay.endpoint,result.grant.getString("access_token"))){
            result.info=client.initialize();
            switch(screen){
                case "file":result.preview=client.read(at);break;
                case "resource":result.preview=client.resource(at);break;
                case "list":result.items=client.list(at);break;
                case "tools":result.items=client.tools();break;
                default:
                    if(index==1) {
                        result.tools=client.tools();result.items=client.resources();
                        for(int i=0;i<result.tools.length();i++)
                            if("shell".equals(result.tools.getJSONObject(i).optString("name")))result.shell=true;
                    }else{
                        try{result.items=client.list("/_hosts");}
                        catch(Mcp.Unauthorized|Mcp.HumanAction stop){throw stop;}
                        catch(java.io.IOException e){
                            result.items=client.list("/");result.single=true;
                        }
                    }
            }
        }
        return result;
    }

    private void failure(LinearLayout body,Exception e){
        body.removeAllViews();
        space(body,22);
        text(body,error(e),16,sub,false);space(body,20);
        if(e instanceof Mcp.HumanAction){
            add(body,button("打开授权页",true,()->browser(((Mcp.HumanAction)e).url)));
            space(body,10);
        }
        add(body,button("重试",false,this::show));
        space(body,10);
        add(body,button("重新登录",false,()->connect(current.endpoint,false)));
    }
    private String deviceIcon(String name){
        String n=name.toLowerCase(Locale.ROOT);
        if(n.contains("phone")||n.contains("pixel")||n.contains("android"))return "phone";
        if(n.contains("server")||n.contains("relay")||n.contains("dmit"))return "relay";
        return "pc";
    }
    private void entries(LinearLayout l,Snapshot s,boolean home){
        int count=s.items.length();
        if(home){
            LinearLayout summary=add(l,line(false));
            if(!s.single){
                View dot=put(summary,new View(this),dp(8),dp(8),0);
                dot.setBackground(box(good,5));space(summary,9);
            }
            put(summary,type(s.single?"当前挂载":count+" 台在线",14,sub,true),wrap,wrap,0);
            fill(summary);
            TextView action=put(summary,type("授权新设备",14,blue,true),wrap,dp(46),0);
            action.setGravity(Gravity.CENTER);pad(action,10,0);hit(action,0,18,this::code);
            space(l,12);
        }
        if(!home && !worker() && count>0){
            for(int i=0;i<count;i++){
                JSONObject item=s.items.optJSONObject(i);
                if(item!=null&&item.has("access_url")){
                    text(l,"长按项目管理访问权限",13,sub,false);space(l,8);break;
                }
            }
        }
        if(count==0){
            text(l,home?"还没有设备在线":"此目录为空",16,sub,false);return;
        }
        int[] offset={0};
        Runnable chunk=new Runnable(){
            public void run(){
                int until=Math.min(count,offset[0]+80);
                while(offset[0]<until){
                    JSONObject item=s.items.optJSONObject(offset[0]++);
                    if(item==null)continue;
                    String name=item.optString("name"),path=item.optString("path"),perms=item.optString("mode");
                    boolean dir="directory".equals(item.optString("kind"));
                    boolean host=home&&!s.single || "/_hosts".equals(location);
                    boolean executable=!dir && perms.matches("0?[1357][0-7]{2}");
                    String glyph=host?deviceIcon(name):dir?"folder":executable?"terminal":"doc";
                    String detail=host?null:dir?"目录":executable?"可执行挂载 · 仅查看信息":item.has("size")?
                            android.text.format.Formatter.formatShortFileSize(Main.this,item.optLong("size")):"文件";
                    Runnable click=dir?()->browse(path):executable?()->properties(item):()->file(path);
                    LinearLayout r=row(l,glyph,name,detail,host||dir?blue:sub,click);
                    r.setOnLongClickListener(v->{properties(item);return true;});
                    if(host){
                        r.setMinimumHeight(dp(76));
                        View status=new View(Main.this);status.setBackground(box(good,6));
                        r.addView(status,r.getChildCount()-1,new LinearLayout.LayoutParams(dp(7),dp(7)));
                    }
                }
                if(offset[0]<count){
                    TextView next=add(l,button("显示更多",false,()->{}));
                    next.setOnClickListener(v->{l.removeView(v);run();});
                }
            }
        };
        chunk.run();
        if(home){
            space(l,24);
            View divider=put(l,new View(this),full,1,0);divider.setBackgroundColor(hair);space(l,10);
            row(l,"folder","全部挂载","从根目录浏览",sub,()->browse("/"));
        }
    }
    private void properties(JSONObject item){
        LinearLayout l=line(true);
        text(l,item.optString("name"),23,ink,true);space(l,10);
        text(l,item.optString("path"),14,sub,false).setTextIsSelectable(true);
        space(l,12);text(l,"权限  "+item.optString("mode","—"),15,ink,false);
        String url=item.optString("access_url","");
        if(!url.isEmpty()){
            space(l,18);add(l,button("管理访问权限",true,()->browser(url)));
        }else if(!worker()){
            space(l,18);add(l,button("前往挂载管理",false,()->browser(current.portal(profile,"mounts"))));
        }
        sheet(l);
    }
    private void preview(LinearLayout l,String value){
        TextView content=text(l,value.isEmpty()?"空文件":value,14,ink,false);
        content.setTypeface(Typeface.MONOSPACE);content.setLineSpacing(dp(6),1);
        content.setTextIsSelectable(true);content.setBreakStrategy(Layout.BREAK_STRATEGY_SIMPLE);
    }
    private void resources(LinearLayout l,Snapshot s){
        JSONObject server=s.info.optJSONObject("serverInfo");
        if(server!=null){
            String version=server.optString("version","");
            text(l,server.optString("name")+(version.isEmpty()?"":"  ·  "+version),14,sub,false);
        }
        space(l,20);
        if(s.shell)row(l,"folder","挂载目录","设备与共享资源",blue,()->browse("/"));
        if(s.tools.length()>0)row(l,"grid","可用工具",s.tools.length()+" 项",sub,()->{mode="tools";show();});
        section(l,"MCP 资源");
        if(s.items.length()==0){
            text(l,s.info.optJSONObject("capabilities").has("resources")?"暂无资源":
                    s.shell?"此中继通过挂载目录提供资源。":"此中继没有提供资源列表。",15,sub,false);
        }else resourcePage(l,s.items,0);
        section(l,"协议");
        text(l,"MCP  "+s.info.optString("protocolVersion"),14,sub,false);
    }
    private void resourcePage(LinearLayout l,JSONArray data,int start){
        int end=Math.min(start+60,data.length());
        for(int i=start;i<end;i++){
            JSONObject item=data.optJSONObject(i);if(item==null)continue;
            String uri=item.optString("uri"),name=item.optString("name",uri);
            row(l,"doc",name,item.optString("mimeType",uri),blue,()->{
                mode="resource";location=uri;resourceName=name;show();
            });
        }
        if(end<data.length())add(l,button("显示更多",false,()->{})).setOnClickListener(v->{
            l.removeView(v);resourcePage(l,data,end);
        });
    }
    private void tools(LinearLayout l,JSONArray data){
        text(l,"查看中继提供的功能和参数。",14,sub,false);space(l,12);
        for(int i=0;i<Math.min(data.length(),150);i++){
            JSONObject item=data.optJSONObject(i);if(item==null)continue;
            String name=item.optString("name");
            row(l,"grid",name,item.optString("description"),sub,()->{
                LinearLayout d=line(true);text(d,name,22,ink,true);space(d,12);
                text(d,item.optString("description"),15,sub,false).setTextIsSelectable(true);
                section(d,"输入参数");
                preview(d,item.optString("inputSchema","{}"));sheet(d);
            });
        }
        if(data.length()>150)text(l,"已显示前 150 项",13,sub,false);
    }
    private boolean worker(){return profile.optString("issuer").endsWith("/client-oauth")
            || "worker".equals(profile.optString("kind"));}
    private void authorization(LinearLayout l){
        if(managed){
            queue=add(l,line(true));reloadInbox();
        }else{
            text(l,"此中继在网页上确认授权。",15,sub,false);
        }
        section(l,"访问管理");
        row(l,"key","输入设备码","核对新设备上的短码",blue,this::code);
        if(!worker())row(l,"folder","管理资源权限","在中继网页上查看、授予或撤销",sub,
                ()->browser(current.portal(profile,"mounts")));
        if(managed)row(l,"bell","审批通知",Watch.running()?"正在接收":"按需开启，持续一小时",sub,this::notifySheet);
    }
    private void reloadInbox(){
        if(queue==null||busy||!managed)return;
        clock.removeCallbacks(refreshInbox);
        LinearLayout l=queue;
        Relay r=current;
        busy=true;
        if(l.getChildCount()==0)text(l,"正在检查授权请求",15,sub,false);
        run(r::inbox,box->{
            busy=false;l.removeAllViews();approvals=0;
            JSONArray items=box.optJSONArray("requests");
            String account=box.optString("account");
            text(l,account.isEmpty()?r.label:account,14,sub,true);space(l,18);
            if(items!=null)for(int i=0;i<items.length();i++){
                JSONObject req=items.optJSONObject(i);
                if(!Review.valid(req))continue;
                approvals++;
                boolean number="number".equals(req.optString("mode"));
                row(l,number?"key":"shield",req.optString("title"),req.optString("detail"),blue,()->Review.open(this,r,req));
            }
            if(approvals==0)row(l,"yes","暂无待审批请求",null,good,null);
            navigation();if(visible)clock.postDelayed(refreshInbox,20000);
        },e->{
            busy=false;l.removeAllViews();approvals=0;navigation();
            row(l,"refresh",error(e),"点按重试",red,this::reloadInbox);
        });
    }
    private void code(){
        LinearLayout l=line(true);
        text(l,"授权新设备",23,ink,true);space(l,10);text(l,current.origin,14,sub,false);
        space(l,22);
        EditText value=add(l,input("XXXX-XXXX"));
        value.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        value.setFilters(new InputFilter[]{new InputFilter.LengthFilter(16),new InputFilter.AllCaps()});
        value.setTextSize(22);value.setTypeface(Typeface.MONOSPACE);value.setGravity(Gravity.CENTER);
        space(l,10);text(l,"输入新设备显示的 8 位短码，在中继网页核对并确认。",14,sub,false);
        space(l,22);
        TextView go=add(l,button("继续",true,()->{}));Dialog d=sheet(l);
        go.setOnClickListener(v->{
            String raw=value.getText().toString().replaceAll("[- ]","").toUpperCase(Locale.ROOT);
            if(!raw.matches("[A-HJ-NP-Z2-9]{8}")){value.setError("请核对设备码");return;}
            d.dismiss();
            browser(current.portal(profile,"device")+"?user_code="+raw.substring(0,4)+"-"+raw.substring(4));
        });
        value.requestFocus();value.postDelayed(()->getSystemService(InputMethodManager.class).showSoftInput(value,0),190);
    }
    private void switcher(){
        LinearLayout l=line(true);text(l,"切换中继",23,ink,true);space(l,16);
        Dialog d=sheet(l);
        for(Relay r:Relay.all(this)){
            boolean selected=current.id.equals(r.id);
            row(l,selected?"yes":"relay",r.label,r.endpoint,selected?blue:sub,()->{
                d.dismiss();choose(r);
            });
        }
        space(l,18);
        add(l,button("添加中继",true,()->{d.dismiss();connect("",false);}));
    }
    private void settings(){
        LinearLayout l=line(true);
        text(l,current.label,23,ink,true);space(l,8);
        text(l,current.endpoint,14,sub,false).setTextIsSelectable(true);space(l,18);
        Dialog d=sheet(l);
        row(l,"relay","中继列表",null,blue,()->{d.dismiss();switcher();});
        row(l,"doc","修改名称",null,sub,()->{
            d.dismiss();LinearLayout edit=line(true);text(edit,"中继名称",22,ink,true);space(edit,18);
            EditText name=add(edit,input("中继名称"));
            name.setFilters(new InputFilter[]{new InputFilter.LengthFilter(42)});
            name.setText(current.label);name.selectAll();
            space(edit,18);TextView save=add(edit,button("保存",true,()->{}));Dialog dialog=sheet(edit);
            save.setOnClickListener(v->{
                current.rename(name.getText().toString());current=Relay.find(this,current.id);dialog.dismiss();show();
            });
        });
        if(managed||Watch.running())row(l,"bell","审批通知",null,sub,()->{d.dismiss();notifySheet();});
        row(l,"web","打开中继网页",null,sub,()->{d.dismiss();browser(current.origin+"/");});
        row(l,"key","重新登录",null,sub,()->{d.dismiss();connect(current.endpoint,false);});
        row(l,"lock","移除此中继",null,red,()->{d.dismiss();remove();});
    }
    private void remove(){
        new AlertDialog.Builder(this).setTitle("从手机移除 "+current.label+"？")
            .setMessage("清除此中继的本机登录并停止接收它的通知。其他设备保持登录。")
            .setNegativeButton("取消",null).setPositiveButton("移除",(d,n)->{
                Relay old=current;reset();
                run(()->{old.remove();Watch.clear(this,old);return Relay.all(this);},all->{
                    if(all.isEmpty())Watch.stop(this);
                    choose(all.isEmpty()?null:all.get(0));
                },e->{note(error(e));show();});
            }).show();
    }
    private void notifySheet(){
        boolean on=Watch.running();
        LinearLayout l=line(true);text(l,"审批通知",23,ink,true);space(l,12);
        text(l,on?"正在检查已获管理权限的中继。":"接下来一小时，每隔约 20 秒检查已获管理权限的中继。可随时从通知栏停止。",15,sub,false);
        space(l,20);TextView toggle=add(l,button(on?"停止接收":"接收一小时",true,()->{}));Dialog d=sheet(l);
        toggle.setOnClickListener(v->{
            d.dismiss();
            if(on)Watch.stop(this);
            else if(Build.VERSION.SDK_INT>=33 && checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS)!=PackageManager.PERMISSION_GRANTED){
                requestPermissions(new String[]{android.Manifest.permission.POST_NOTIFICATIONS},5);return;
            }else Watch.start(this);
            delayedUpdate();
        });
    }
    private void delayedUpdate(){
        int ticket=generation;
        clock.postDelayed(()->{if(ticket==generation && visible && tab==2)show();},450);
    }
    @Override public void onRequestPermissionsResult(int id,String[] permissions,int[] grants){
        super.onRequestPermissionsResult(id,permissions,grants);
        if(id==5 && grants.length>0 && grants[0]==PackageManager.PERMISSION_GRANTED){Watch.start(this);delayedUpdate();}
        else if(id==5)note("未开启通知，可在授权页查看请求");
    }
}
