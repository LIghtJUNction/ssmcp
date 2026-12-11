package app.ssmcp.relay;

import android.app.*;
import app.ssmcp.relay.BrowseStore.Page;
import app.ssmcp.relay.BrowseStore.Snapshot;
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
    private LinearLayout queue,content;
    private String inboxText;
    private final BrowseStore store=new BrowseStore();
    private final Runnable releaseConnection=()->IO.execute(store::close);
    private Page activePage;
    private Snapshot displayed;
    private TextView hint;
    private long lastBadge;
    private Symbol refreshIcon;
    private boolean manual,submitting;
    private int feedback,badgeRequest;
    private boolean returningFromAccess;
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
        Watch.migrate(this);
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
        UpdateSheet.resumed(this);
        if(awaitingBrowser && retrySignIn!=null)retrySignIn.setVisibility(View.VISIBLE);
        clock.removeCallbacks(releaseConnection);
        if(returningFromAccess){returningFromAccess=false;invalidateAccess();return;}
        if(queue!=null && !busy)reloadInbox();
        else if(activePage!=null && activePage.slot!=2 && !busy){
            if(!store.fresh(activePage))sync(false);
            else badge();
        }
    }
    @Override protected void onPause(){
        visible=false;clock.removeCallbacks(refreshInbox);
        clock.postDelayed(releaseConnection,60000);
        super.onPause();
    }
    @Override protected void onDestroy(){
        clock.removeCallbacks(releaseConnection);
        reset();releaseConnection.run();super.onDestroy();
    }
    private void reset(){
        generation++;busy=false;queue=null;
        refreshIcon=null;manual=false;submitting=false;feedback++;badgeRequest++;
        activePage=null;displayed=null;content=null;hint=null;inboxText=null;
        awaitingBrowser=false;retrySignIn=null;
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
        fill(bar);
        put(bar,button("应用更新",false,()->new UpdateSheet(this)),wrap,dp(48),0);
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
        TextView heading=title(page,token==null?"等待登录":"正在连接");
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
                    ()->runOnUiThread(()->{
                        if(auth!=login)return;
                        heading.setText("正在连接");
                        receivedCallback(auth);
                    }),
                    activation->runOnUiThread(()->{
                        if(auth!=login)return;
                        heading.setText("等待 GitHub 确认");
                        retrySignIn.setText("返回 GitHub");
                        retrySignIn.setOnClickListener(v->{
                            if(auth==login && awaitingBrowser)signInTab(auth,activation);
                        });
                        retrySignIn.setVisibility(View.VISIBLE);
                    }));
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
        current=r;approvals=0;lastBadge=0;managed=false;profile=new JSONObject();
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
        refreshIcon=put(bar,new Symbol("refresh",ink),dp(48),dp(48),0);
        refreshIcon.setContentDescription("刷新");
        hit(refreshIcon,0,24,this::refresh);
        put(bar,icon("menu",ink,"中继设置",this::settings),dp(48),dp(48),0);
        nav=add(root,line(false));
        navigation();
        space(page,16);
        String heading=top?new String[]{"设备","资源","授权"}[tab]:
                "resource".equals(mode)?resourceName:"tools".equals(mode)?"可用工具":
                Directory.basename(location);
        TextView header=title(page,heading);
        header.setMaxLines(3);header.setEllipsize(TextUtils.TruncateAt.END);
        if(!top && !"tools".equals(mode)){
            space(page,8);TextView path=text(page,location,13,sub,false);
            path.setTextIsSelectable(true);path.setMaxLines(4);
        }
        space(page,16);
        content=add(page,line(true));
        activePage=new Page(current,tab,mode,location);
        sync(false);
    }
    private void refresh(){
        if(activePage==null || manual)return;
        if(submitting){note("正在提交请求，请稍后刷新");return;}
        manual=true;feedback++;badgeRequest++;lastBadge=0;
        refreshIcon.change("refresh",blue,"正在刷新");
        // A single acknowledgement on tap. Automatic reads leave the toolbar still.
        refreshIcon.animate().cancel();
        refreshIcon.setRotation(-75f);
        refreshIcon.animate().rotation(0f).setDuration(180).setInterpolator(settle).start();
        if(busy)return; // Join an active read. A pending disk restore will go to the network.
        if(queue!=null){reloadInbox();return;}
        sync(true);
    }
    private void refreshed(boolean ok){
        if(!manual||refreshIcon==null)return;
        manual=false;
        Symbol icon=refreshIcon;
        int id=++feedback;
        String message=ok?"已刷新":"刷新失败，点按重试";
        icon.animate().cancel();icon.setRotation(0f);
        icon.change(ok?"yes":"failed",ok?good:red,message);
        icon.announceForAccessibility(message);
        clock.postDelayed(()->{if(icon==refreshIcon && id==feedback)icon.change("refresh",ink,"刷新");},ok?1400:2400);
    }
    private void invalidateAccess(){
        if(activePage==null)return;
        final Page p=activePage;
        lastBadge=0;
        generation++;busy=true;
        run(()->{store.invalidate(p.relay,p.epoch);return true;},ok->{
            busy=false;
            if(queue!=null)reloadInbox();else sync(true);
        },e->{busy=false;refreshed(false);failure(content,e);});
    }
    private void sync(boolean force){
        Page p=activePage;
        if(p==null||busy)return;
        Snapshot hit=store.peek(p);
        if(hit!=null){
            render(hit);
            if(!force && store.fresh(p)){badge();return;}
        }
        busy=true;
        if(displayed==null){
            final int ticket=generation;
            content.removeAllViews();
            clock.postDelayed(()->{
                if(ticket==generation&&busy&&displayed==null&&content!=null&&content.getChildCount()==0)
                    text(content,"正在读取…",14,sub,false);
            },650);
        }
        if(!force && hit==null && p.persistent()){
            run(()->store.restore(p),saved->{
                if(saved!=null){
                    render(saved);
                    if(!manual && store.fresh(p)){busy=false;badge();return;}
                }
                fetch(p,manual);
            },ignored->fetch(p,manual));
        }else fetch(p,force);
    }
    private void fetch(Page p,boolean force){
        run(()->store.read(p,force),snapshot->{
            busy=false;
            if(hint!=null){page.removeView(hint);hint=null;}
            render(snapshot);
            if(queue==null)refreshed(true);
            badge();
        },e->{
            busy=false;refreshed(false);
            if(displayed!=null && p.persistent() && BrowseStore.transientFailure(e) && store.peek(p)!=null){
                if(hint==null){
                    hint=type("暂时离线 · 显示上次内容",13,sub,false);
                    pad(hint,0,8);
                    page.addView(hint,page.indexOfChild(content));
                }
                return;
            }
            displayed=null;
            if(hint!=null){page.removeView(hint);hint=null;}
            failure(content,e);
        });
    }
    private void render(Snapshot s){
        if(s==displayed || (displayed!=null&&s.wire!=null&&s.wire.equals(displayed.wire))){
            return;
        }
        int y=displayed==null?0:scroll.getScrollY();
        displayed=s;
        content.removeAllViews();
        profile=s.profile;managed=profile.optBoolean("managed");
        if(activePage.slot==2 && !managed)refreshIcon.setVisibility(View.GONE);
        if(!managed&&approvals!=0){approvals=0;navigation();}
        if("home".equals(mode)&&tab==2)authorization(content);
        else if("home".equals(mode)&&tab==1)resources(content,s);
        else if("tools".equals(mode))tools(content,s.tools);
        else if(s.preview!=null)preview(content,s.preview);
        else entries(content,s,"home".equals(mode));
        if(y>0){
            ScrollView view=scroll;
            view.post(()->{if(view==scroll)view.scrollTo(0,y);});
        }
    }
    private void badge(){
        if(!managed||!"home".equals(mode)||tab==2)return;
        if(lastBadge>0&&BrowseStore.now()-lastBadge<20000)return;
        int request=++badgeRequest;
        Page target=activePage;
        run(current::inbox,box->{
            if(request!=badgeRequest||!target.current())return;
            lastBadge=BrowseStore.now();
            int count=0;
            JSONArray list=box.optJSONArray("requests");
            if(list!=null)Watch.reconcile(this,current,target.epoch,list);
            if(list!=null)for(int i=0;i<list.length();i++)if(Review.valid(list.optJSONObject(i)))count++;
            if(approvals!=count){approvals=count;navigation();}
        },ignored->{if(request==badgeRequest && approvals!=0){approvals=0;navigation();}});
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
            hit(tile,0,20,()->{if(tab!=n||!"home".equals(mode))home(n);});
        }
    }
    private void failure(LinearLayout body,Exception e){
        body.removeAllViews();
        space(body,22);
        text(body,error(e),16,sub,false);space(body,20);
        if(e instanceof Mcp.HumanAction){
            add(body,button("打开授权页",true,()->openAccess(((Mcp.HumanAction)e).url)));
            space(body,10);
        }
        add(body,button("重试",false,this::refresh));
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
        final JSONArray items=s.items;
        int count=items.length();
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
                JSONObject item=items.optJSONObject(i);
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
                    JSONObject item=items.optJSONObject(offset[0]++);
                    if(item==null)continue;
                    String path=item.optString("path"),perms=item.optString("mode");
                    boolean dir="directory".equals(item.optString("kind"));
                    boolean host=home&&!s.single || "/_hosts".equals(location) || (dir && Directory.device(path));
                    String name=Directory.name(item.optString("name"),path);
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
        String url=item.optString("access_url","");
        if(!url.isEmpty()&&!worker()){
            boolean editable=item.optBoolean("can_manage",false) && displayed!=null && displayed.info!=null
                    && displayed.info.optJSONObject("serverInfo")!=null
                    && "ssmcp-filesystem".equals(displayed.info.optJSONObject("serverInfo").optString("name"));
            AccessPanel.open(this,item,editable,request->requestAccess(item,request),()->openAccess(url));
            return;
        }
        LinearLayout l=line(true);
        text(l,Directory.name(item.optString("name"),item.optString("path")),23,ink,true);space(l,10);
        text(l,item.optString("path"),14,sub,false).setTextIsSelectable(true);
        space(l,12);text(l,"权限  "+item.optString("mode","—"),15,ink,false);
        if(!worker()){
            space(l,18);add(l,button("查看中继权限页",false,()->openAccess(current.portal(profile,"mounts"))));
        }
        sheet(l);
    }
    private void requestAccess(JSONObject item,JSONObject request){
        final Relay relay=current;
        if(busy || activePage==null || !activePage.current()){note("正在更新，请稍后再试");return;}
        busy=true;submitting=true;
        run(()->{
            JSONObject g=relay.grant();
            try(Mcp client=new Mcp(relay.endpoint,g.getString("access_token"))){
                JSONObject action=client.requestAccess(item,request);
                if(Relay.managed(g)){
                    try {
                        JSONObject q=Relay.request(relay.inbox().optJSONArray("requests"),action.getString("action_id"));
                        if(Review.valid(q))return new Object[]{q,action};
                    }catch(Exception unavailable){/* A valid action can still be reviewed on its own page. */}
                }
                return new Object[]{null,action};
            }
        },result->{
            busy=false;submitting=false;
            JSONObject q=(JSONObject)result[0],action=(JSONObject)result[1];
            if(q!=null){returningFromAccess=true;Review.open(this,relay,q);return;}
            LinearLayout l=line(true);
            text(l,"等待确认",22,ink,true);space(l,12);
            text(l,action.optString("summary",item.optString("path")),15,ink,false);
            space(l,12);text(l,"中继要求在本站确认。批准前不会修改权限。",14,sub,false);space(l,18);
            TextView button=add(l,button("核对请求",true,()->{}));Dialog d=sheet(l);
            button.setOnClickListener(v->{d.dismiss();openAccess(action.optString("url"));});
        },e->{
            busy=false;submitting=false;
            LinearLayout l=line(true);text(l,"未完成请求",22,ink,true);space(l,12);
            text(l,error(e),15,sub,false);space(l,18);
            TextView button=add(l,button("检查中继上的授权记录",false,()->{}));Dialog d=sheet(l);
            button.setOnClickListener(v->{d.dismiss();openAccess(item.optString("access_url"));});
        });
    }
    private void openAccess(String url){
        // Meter keeps a first-party browser session independent of the app's MCP grant.
        // Let its browser own cookies, prompts and TLS. No token or JS bridge is injected.
        if(!url.startsWith(current.origin+"/")){note("授权页面与当前中继不匹配");return;}
        Intent tabIntent=new Intent(Intent.ACTION_VIEW,Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE);
        Bundle options=new Bundle();
        options.putBinder("android.support.customtabs.extra.SESSION",null);
        tabIntent.putExtras(options);
        tabIntent.putExtra("android.support.customtabs.extra.TOOLBAR_COLOR",bg);
        tabIntent.putExtra("androidx.browser.customtabs.extra.INITIAL_ACTIVITY_HEIGHT_PX",
                (int)(getResources().getDisplayMetrics().heightPixels*.83f));
        tabIntent.putExtra("android.support.customtabs.extra.TITLE_VISIBILITY",1);
        Intent service=new Intent("android.support.customtabs.action.CustomTabsService");
        android.content.pm.ResolveInfo def=getPackageManager().resolveActivity(tabIntent,PackageManager.MATCH_DEFAULT_ONLY);
        String preferred=def==null||def.activityInfo==null?"":def.activityInfo.packageName;
        String selected=null;
        for(android.content.pm.ResolveInfo r:getPackageManager().queryIntentServices(service,0)){
            if(r.serviceInfo==null||!r.serviceInfo.exported)continue;
            String candidate=r.serviceInfo.packageName;
            if(candidate.equals(preferred)){selected=candidate;break;}

        }
        if(selected!=null){
            try{
                tabIntent.setPackage(selected);
                returningFromAccess=true;startActivity(tabIntent);return;
            }catch(ActivityNotFoundException|SecurityException unavailable){returningFromAccess=false;}
        }
        new AlertDialog.Builder(this).setTitle("需要在中继确认")
                .setMessage("当前浏览器不支持应用内标签。可以选择在浏览器中打开 "+current.origin+"。")
                .setNegativeButton("取消",null).setPositiveButton("打开浏览器",(d,i)->{
                    returningFromAccess=true;browser(url);
                }).show();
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
            text(l,"此中继需要在确认页完成审批。",15,sub,false);
        }
        section(l,"访问管理");
        row(l,"key","输入设备码","核对新设备上的短码",blue,this::code);
        if(!worker())row(l,"folder","管理资源权限","选择挂载，长按查看或修改权限",sub,
                ()->{tab=0;browse("/_hosts");});
        if(managed)row(l,"bell","审批通知",notificationState(),sub,this::notifySheet);
    }
    private void reloadInbox(){
        if(queue==null||busy||!managed)return;
        clock.removeCallbacks(refreshInbox);
        LinearLayout l=queue;
        Relay r=current;
        Page target=activePage;
        busy=true;
        run(r::inbox,box->{
            busy=false;
            if(!target.current()){refreshed(false);return;}
            refreshed(true);lastBadge=BrowseStore.now();
            JSONArray raw=box.optJSONArray("requests"),items=new JSONArray();
            if(raw!=null)Watch.reconcile(this,r,target.epoch,raw);
            if(raw!=null)for(int i=0;i<raw.length();i++)
                if(Review.valid(raw.optJSONObject(i)))items.put(raw.optJSONObject(i));
            String account=box.optString("account");
            String signature=account+"\n"+items;
            if(visible)clock.postDelayed(refreshInbox,20000);
            if(signature.equals(inboxText))return;
            inboxText=signature;
            l.removeAllViews();approvals=0;
            text(l,account.isEmpty()?r.label:account,14,sub,true);space(l,18);
            if(items!=null)for(int i=0;i<items.length();i++){
                JSONObject req=items.optJSONObject(i);
                if(!Review.valid(req))continue;
                approvals++;
                boolean number="number".equals(req.optString("mode"));
                row(l,number?"key":"shield",req.optString("title"),req.optString("detail"),blue,()->{returningFromAccess=true;Review.open(this,r,req);});
            }
            if(approvals==0)row(l,"yes","暂无待审批请求",null,good,null);
            navigation();
        },e->{
            busy=false;refreshed(false);inboxText=null;l.removeAllViews();approvals=0;navigation();
            if(visible)clock.postDelayed(refreshInbox,30000);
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
        space(l,10);text(l,"输入新设备显示的 8 位短码，核对设备名称后确认。",14,sub,false);
        space(l,22);
        TextView go=add(l,button("继续",true,()->{}));Dialog d=sheet(l);
        go.setOnClickListener(v->{
            String raw=value.getText().toString().replaceAll("[- ]","").toUpperCase(Locale.ROOT);
            if(!raw.matches("[A-HJ-NP-Z2-9]{8}")){value.setError("请核对设备码");return;}
            d.dismiss();
            openAccess(current.portal(profile,"device")+"?user_code="+raw.substring(0,4)+"-"+raw.substring(4));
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
        if(managed||Watch.enabled(this))row(l,"bell","审批通知",notificationState(),sub,()->{d.dismiss();notifySheet();});
        row(l,"web","打开中继网页",null,sub,()->{d.dismiss();browser(current.origin+"/");});
        row(l,"refresh","应用更新",null,sub,()->{d.dismiss();new UpdateSheet(this);});
        row(l,"key","重新登录",null,sub,()->{d.dismiss();connect(current.endpoint,false);});
        row(l,"lock","移除此中继",null,red,()->{d.dismiss();remove();});
    }
    private void remove(){
        new AlertDialog.Builder(this).setTitle("从手机移除 "+current.label+"？")
            .setMessage("清除此中继的本机登录并停止接收它的通知。其他设备保持登录。")
            .setNegativeButton("取消",null).setPositiveButton("移除",(d,n)->{
                Relay old=current;reset();
                run(()->{store.invalidate(old,old.cacheEpoch());old.remove();Watch.clear(this,old);return Relay.all(this);},all->{
                    if(all.isEmpty())Watch.stop(this);
                    choose(all.isEmpty()?null:all.get(0));
                },e->{note(error(e));show();});
            }).show();
    }
    private String notificationState(){
        return !Watch.enabled(this)?"已关闭":Watch.allowed(this)?"有新请求时提醒":"系统通知已关闭";
    }
    private void enableNotifications(){
        if(!Watch.start(this))note("未能开启提醒，请检查系统通知权限");
        delayedUpdate();
    }
    private void notifySheet(){
        boolean on=Watch.enabled(this);
        LinearLayout l=line(true);text(l,"审批通知",23,ink,true);space(l,12);
        text(l,"仅在有新审批请求时通知你。系统定期检查已授权的中继，短时请求可能在提醒前过期。",15,sub,false);
        space(l,20);TextView toggle=add(l,button(on?"关闭通知":"开启通知",true,()->{}));
        TextView settings=Watch.allowed(this)?null:add(l,button("系统通知设置",false,()->{}));
        Dialog d=sheet(l);
        if(settings!=null)settings.setOnClickListener(v->{
            d.dismiss();
            startActivity(new Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                    .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE,getPackageName()));
        });
        toggle.setOnClickListener(v->{
            d.dismiss();
            if(on){Watch.stop(this);delayedUpdate();}
            else if(Build.VERSION.SDK_INT>=33 && checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS)!=PackageManager.PERMISSION_GRANTED){
                requestPermissions(new String[]{android.Manifest.permission.POST_NOTIFICATIONS},5);return;
            }else enableNotifications();
        });
    }
    private void delayedUpdate(){
        int ticket=generation;
        clock.postDelayed(()->{if(ticket==generation && visible && tab==2)show();},450);
    }
    @Override public void onRequestPermissionsResult(int id,String[] permissions,int[] grants){
        super.onRequestPermissionsResult(id,permissions,grants);
        if(id==5 && grants.length>0 && grants[0]==PackageManager.PERMISSION_GRANTED)enableNotifications();
        else if(id==5)note("未开启通知，可在授权页查看请求");
    }
}
