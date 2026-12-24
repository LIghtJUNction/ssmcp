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
import java.util.function.BiConsumer;
import java.util.function.Consumer;

/** Each navigation change invalidates any earlier asynchronous render. */
public final class Main extends Surface {
    private static final ExecutorService IO=Executors.newFixedThreadPool(4);
    private LinearLayout root,page,bar,nav;
    private Setup setup;
    private final Workbench desk=new Workbench(this,this::invalidateAccess);
    private String username="";
    private TextView announcement;
    private float swipeX,swipeY;
    private boolean swiping,eligible;
    @Override public boolean dispatchTouchEvent(MotionEvent event){
        if(gate.blocked())return true;
        int action=event.getActionMasked();
        float dx=event.getX()-swipeX,dy=event.getY()-swipeY;
        if(action==MotionEvent.ACTION_DOWN){
            swipeX=event.getX();swipeY=event.getY();swiping=false;
            eligible=current!=null&&!adding&&!submitting&&"home".equals(mode)&&scroll!=null
                    &&swipeX>dp(22)&&swipeX<root.getWidth()-dp(22)&&swipeY>scroll.getTop()&&swipeY<scroll.getBottom();
        }else if(action==MotionEvent.ACTION_POINTER_DOWN)eligible=false;
        else if(action==MotionEvent.ACTION_MOVE&&eligible&&!swiping){
            if(Math.abs(dy)>dp(12)&&Math.abs(dy)>Math.abs(dx))eligible=false;
            else if(Math.abs(dx)>dp(20)&&Math.abs(dx)>1.8f*Math.abs(dy)){
                swiping=true; MotionEvent cancel=MotionEvent.obtain(event);
                cancel.setAction(MotionEvent.ACTION_CANCEL);super.dispatchTouchEvent(cancel);cancel.recycle();
            }
        }
        if(swiping){
            int target=tab+(dx<0?1:-1);
            boolean valid=eligible&&target>=0&&target<3;
            if(action==MotionEvent.ACTION_UP||action==MotionEvent.ACTION_CANCEL){
                swiping=false;
                if(action==MotionEvent.ACTION_UP&&valid&&Math.abs(dx)>dp(55)&&Math.abs(dx)>Math.abs(dy)*1.45f){
                    home(target);
                    scroll.setTranslationX(dx<0?dp(30):-dp(30));
                }
                scroll.animate().translationX(0).setDuration(185).setInterpolator(settle).start();
            }else if(action==MotionEvent.ACTION_MOVE)scroll.setTranslationX(Math.max(-dp(55),Math.min(dp(55),dx*(valid?.28f:.06f))));
            return true;
        }
        return super.dispatchTouchEvent(event);
    }
    @Override void afterUnlock(){
        if(visible)resumeUnlocked();
    }
    @Override protected void onActivityResult(int request,int result,Intent data){
        super.onActivityResult(request,result,data);
        if(setup!=null){setup.result(request);return;}
        desk.result(request,result,data);
    }
    private ScrollView scroll;
    private volatile Relay current;
    private Login login;
    private TextView retrySignIn;
    private boolean awaitingBrowser;
    private volatile int generation;
    private int tab;
    private String location="",resourceName="";
    private boolean adding,busy,visible;
    private String mode="home";
    private JSONObject profile=new JSONObject();
    private final Handler clock=new Handler(Looper.getMainLooper());
    private int approvals;
    private boolean managed,relayFilesystem;
    private final Runnable refreshInbox=()->{if(visible && mode.equals("home") && tab==2 && !busy)reloadInbox();};
    private LinearLayout queue,noticeQueue,content;
    private String inboxText,noticeText,noticeAccount="";
    private boolean noticeLoading;
    private int noticeRequest;
    private final java.util.Set<String> nativeNoticeIds=new java.util.HashSet<>();
    private final BrowseStore store=new BrowseStore();
    private final Runnable releaseConnection=()->IO.execute(store::close);
    private Page activePage;
    private Snapshot displayed;
    private TextView hint;
    private String directoryQuery="";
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
                runOnUiThread(()->{if(ticket==generation&&!isDestroyed())gate.whenUnlocked(()->{if(ticket==generation&&!isDestroyed())done.accept(t);});});
            }catch(Exception e){
                runOnUiThread(()->{if(ticket==generation&&!isDestroyed())gate.whenUnlocked(()->{if(ticket==generation&&!isDestroyed())fail.accept(e);});});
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
        layout();
        setup=new Setup(this,page,()->{
            setup=null;
            openRelay(state);
        });
    }
    private void openRelay(Bundle state){
        Watch.migrate(this);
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
    boolean isResumedForSetup(){return visible;}
    int previewGeneration(){return generation;}
    boolean selectedPreview(Relay relay,String epoch,int context){
        Relay selected=current;
        return context==generation && selected!=null && selected.id.equals(relay.id)
                && selected.current(epoch) && relay.current(epoch);
    }
    boolean canShowPreview(Relay relay,String epoch,int context){
        return visible&&!gate.blocked()&&!isFinishing()&&!isDestroyed()&&selectedPreview(relay,epoch,context);
    }
    @Override protected void onResume(){
        super.onResume();
        visible=true;
        if(!gate.blocked())resumeUnlocked();
    }
    private void resumeUnlocked(){
        if(setup!=null){setup.resume();return;}
        desk.afterUnlock();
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
        visible=false;desk.pausePreview();clock.removeCallbacks(refreshInbox);
        clock.postDelayed(releaseConnection,60000);
        super.onPause();
    }
    @Override protected void onDestroy(){
        clock.removeCallbacks(releaseConnection);
        if(setup!=null)setup.close();
        desk.close();reset();releaseConnection.run();super.onDestroy();
    }
    private void reset(){
        generation++;desk.resetPreviewContext();busy=false;queue=null;noticeQueue=null;
        noticeLoading=false;noticeRequest++;noticeText=null;noticeAccount="";nativeNoticeIds.clear();
        announcement=null;refreshIcon=null;manual=false;submitting=false;feedback++;badgeRequest++;
        activePage=null;displayed=null;content=null;hint=null;inboxText=null;directoryQuery="";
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
        if(gate.blocked())return;
        if(setup!=null){finish();return;}
        if(adding){
            if(busy){retryConnect(pendingUrl,byToken);return;}
            if(current==null){finish();return;}
            show();return;
        }
        if(FhsLayout.projected(mode)){
            int pos=location.lastIndexOf('/');
            String prev=pos<=0?"/":location.substring(0,pos);
            if("/".equals(location)||"/".equals(prev))home(0);else browseFhs(prev);
        }else if("list".equals(mode)||"file".equals(mode)){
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
    private Relay loginExisting;
    private boolean loginAnother;
    private String loginLabel="";
    void reconnect(Relay owner){
        if(current!=null&&current.id.equals(owner.id)&&!gate.blocked())connectAccount(owner.endpoint,false,owner,false,"");
    }
    private void connect(String url,boolean token){connectAccount(url,token,null,false,"");}
    private void retryConnect(String url,boolean token){connectAccount(url,token,loginExisting,loginAnother,loginLabel);}
    private void connectAccount(String url,boolean token,Relay existing,boolean another,String label){
        layout();loginExisting=existing;loginAnother=another;loginLabel=label;adding=true;pendingUrl=url;byToken=token;
        if(current!=null)put(bar,icon("back",ink,lang("返回","Back"),this::onBackPressed),dp(48),dp(48),0);
        else space(bar,12);
        if(token){
            put(bar,new Mark(false),dp(27),dp(27),0);
            space(bar,10);
        }
        TextView word=type("SSMCP",18,ink,true);
        word.setLetterSpacing(.02f);
        put(bar,word,wrap,wrap,0);
        fill(bar);
        put(bar,icon("settings",sub,lang("偏好设置","Preferences"),this::preferences),dp(48),dp(48),0);
        put(bar,button(lang("应用更新","App updates"),false,()->new UpdateSheet(this)),wrap,dp(48),0);
        if(!token){
            fill(page);
            put(page,new Mark(false),full,dp(102),0);
            space(page,52);
        }else space(page,32);
        title(page,existing!=null?lang("重新登录账户","Sign in again"):another?lang("添加另一个账户","Add another account"):current==null?lang("连接中继","Connect to a relay"):lang("添加中继","Add a relay"));
        space(page,10);
        text(page,token?lang("使用这个中继签发的 MCP 访问令牌。","Enter an MCP access token issued by this relay."):lang("输入中继地址，在浏览器中登录。","Enter the relay address to sign in with your browser."),15,sub,false);
        space(page,26);
        EditText address=add(page,input("relay.example.com"));
        address.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_VARIATION_URI|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        address.setContentDescription(lang("中继地址","Relay address"));
        address.setText(url);address.setSelection(url.length());
        if(existing!=null||another)address.setEnabled(false);
        EditText alias=input(lang("本机账户名称","Local account name"));
        if(another){space(page,12);alias.setText(label);alias.setFilters(new InputFilter[]{new InputFilter.LengthFilter(42)});add(page,alias);
            text(page,lang("请在浏览器选择另一个账户；已有账户不会被替换。","Select a different account in your browser. Existing accounts will not be replaced."),14,sub,false);}
        EditText secret=input(lang("MCP 访问令牌","MCP access token"));
        secret.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_VARIATION_PASSWORD);
        secret.setContentDescription(lang("MCP 访问令牌","MCP access token"));
        if(token){space(page,12);add(page,secret);}
        TextView err=text(page,"",14,red,false);
        err.setVisibility(View.GONE);err.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        space(page,16);
        final boolean[] passkey={false};
        Runnable start=()->{
            if(busy || !address.isAttachedToWindow())return;
            try {
                String typed=address.getText().toString().trim();
                if(typed.isEmpty()){address.requestFocus();throw new java.io.IOException(lang("请填写中继地址","Enter a relay address."));}
                loginLabel=another?alias.getText().toString().trim():"";
                Relay draft=Relay.draft(this,typed,loginLabel,existing,another);
                String value=secret.getText().toString().trim();
                if(token&&!value.matches("[!-~]+")){secret.requestFocus();throw new java.io.IOException(lang("请填写有效的访问令牌","Enter a valid access token."));}
                authenticate(draft,token?value:null,passkey[0]);
            }catch(Exception ex){err.setVisibility(View.VISIBLE);err.setText(error(ex));}
        };
        TextView signIn=add(page,button(token?lang("连接","Connect"):lang("浏览器 OAuth 登录","Browser OAuth sign-in"),true,start));
        signIn.setTextColor(bg);
        hit(signIn,ink,28,start);
        (token?secret:address).setImeOptions(EditorInfo.IME_ACTION_GO);
        (token?secret:address).setOnEditorActionListener((v,id,ev)->{if(id!=EditorInfo.IME_ACTION_GO && (ev==null || ev.getKeyCode()!=KeyEvent.KEYCODE_ENTER))return false;
            if(ev==null||ev.getAction()==KeyEvent.ACTION_DOWN)start.run();
            return true;});
        space(page,6);
        if(!token){
            add(page,button(lang("使用通行密钥","Sign in with a passkey"),false,()->{
                passkey[0]=true;try{start.run();}finally{passkey[0]=false;}
            }));
            space(page,10);
            section(page,lang("已登录账户的设备审批","Device approval with an existing account"));
            add(page,button(lang("设备码审批","Approve device code"),false,()->approvalEntry(address,false)));
            add(page,button(lang("手机 App 审批","Mobile app approval"),false,()->approvalEntry(address,true)));
            text(page,lang("这两项用于授权其他设备，需要已有账号；首次登录请选择浏览器 OAuth。","These approve another device using an existing account. Use browser OAuth for your own first sign-in."),13,sub,false);
        }
        TextView alternative=add(page,button(token?lang("返回浏览器登录","Sign in with a browser"):lang("使用访问令牌","Use an access token"),false,()->{loginLabel=another?alias.getText().toString().trim():"";retryConnect(address.getText().toString(),!token);}));
        hit(alternative,0,26,()->{loginLabel=another?alias.getText().toString().trim():"";retryConnect(address.getText().toString(),!token);});
        if(token)alternative.setTextSize(14);else {alternative.setTextColor(sub);alternative.setTextSize(14);}
        if(current==null){
            add(page,button(lang("本机服务","Local service"),false,()->new LocalModuleSheet(this)));
            add(page,button(lang("切换运行方式","Change setup"),false,()->Setup.choose(this)));
        }
        fill(page);space(page,22);
        enter(page);
    }
    private void approvalEntry(EditText address,boolean mobile){
        // Approval is not a new consumer login. Never inject the current token into a browser
        // or silently switch to another account on the same relay.
        boolean matching=false;
        try{matching=current!=null && current.active() &&
                current.endpoint.equals(Relay.normalize(this,address.getText().toString()));}
        catch(Exception ignored){}
        if(matching && !gate.blocked()){
            Relay owner=current;
            new AlertDialog.Builder(this)
                    .setTitle(lang("使用已登录账户审批","Approve with existing account"))
                    .setMessage(lang("使用此本机账户审批另一台设备：","Approve another device with this local account: ") + owner.label)
                    .setNegativeButton(lang("取消","Cancel"),null)
                    .setPositiveButton(lang("继续","Continue"),(d,which)->{
                        if(current!=null && current.id.equals(owner.id) && owner.active()&&!gate.blocked()){
                            home(2);
                            if(!mobile)code();
                        }
                    }).show();
            return;
        }
        String title=mobile?lang("手机 App 审批","Mobile app approval"):lang("设备码审批","Approve device code");
        String detail=mobile?lang("手机审批用于已绑定的发布设备。请先使用浏览器 OAuth 登录对应账号，再打开授权页查看待审批请求。通知取决于系统权限和轮询。",
                "Mobile approval is for linked publishing devices. Sign in to the account with browser OAuth, then view pending requests in Approvals. Notifications depend on Android permission and polling."):
                lang("请先登录签发设备码的中继账号，再从授权页核对并批准另一台设备。设备码不是本应用的新登录凭证。",
                "Sign in to the relay account first, then check and approve another device in Approvals. A device code is not a new sign-in for this app.");
        new AlertDialog.Builder(this).setTitle(title).setMessage(detail)
                .setPositiveButton(lang("返回 OAuth 登录","Back to OAuth sign-in"),null).show();
    }
    private void browser(String url){
        try{startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE));}
        catch(ActivityNotFoundException ex){note(lang("未找到可用的浏览器","No browser available"));if(login!=null)login.close();}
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
        retryConnect(pendingUrl,false);
        note(lang("未找到可用的浏览器","No browser available"));
    }
    private void receivedCallback(Login attempt){
        if(attempt!=login || isDestroyed() || isFinishing())return;
        awaitingBrowser=false;
        retrySignIn.setVisibility(View.GONE);
        // Navigation only. No callback query or credential leaves the socket.
        if(!visible)startActivity(new Intent(this,Main.class)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP|Intent.FLAG_ACTIVITY_SINGLE_TOP));
    }
    private void authenticate(Relay draft,String token,boolean preferKey){
        layout();adding=true;busy=true;pendingUrl=draft.endpoint;
        put(bar,icon("back",ink,lang("取消","Cancel"),this::onBackPressed),dp(48),dp(48),0);
        fill(page);put(page,new Mark(true),full,dp(86),0);space(page,26);
        TextView heading=title(page,token==null?lang("等待登录","Waiting for sign-in"):lang("正在连接","Connecting"));
        space(page,10);text(page,draft.origin,16,sub,false);space(page,24);
        final Login auth=login=new Login(draft.endpoint,preferKey);
        if(token==null){
            if(current==null)getSharedPreferences("relays",0).edit().putString("pending",draft.endpoint).apply();
            retrySignIn=add(page,button(lang("重新登录","Sign in again"),true,()->{
                if(auth==login && awaitingBrowser)authenticate(draft,null,preferKey);
            }));
            retrySignIn.setVisibility(View.GONE);
        }
        add(page,button(lang("取消","Cancel"),false,()->retryConnect(draft.endpoint,token!=null)));fill(page);
        run(()->{
            JSONObject g;
            if(token==null)g=auth.signIn(url->runOnUiThread(()->signInTab(auth,url)),
                    ()->runOnUiThread(()->{
                        if(auth!=login)return;
                        heading.setText(lang("正在连接","Connecting"));
                        receivedCallback(auth);
                    }),
                    activation->runOnUiThread(()->{
                        if(auth!=login)return;
                        heading.setText(lang("等待 GitHub 确认","Waiting for GitHub"));
                        retrySignIn.setText(lang("返回 GitHub","Return to GitHub"));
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
            final boolean another=loginAnother,existing=loginExisting!=null;
            run(()->{draft.store(g,existing,another);return Relay.find(this,draft.id);},this::choose,ex->failedLogin(draft,token!=null,ex));
        },ex->failedLogin(draft,token!=null,ex));
    }
    private JSONObject tokenGrant(Relay r,String token) throws Exception {
        return new JSONObject().put("access_token",token);
    }
    private void failedLogin(Relay draft,boolean token,Exception ex){
        retryConnect(draft.endpoint,token);
        String message=error(ex);
        if(english&&message.contains("通行密钥"))message="This relay does not offer passkeys. Use regular sign-in.";
        TextView reason=type(message,14,red,false);pad(reason,0,10);
        page.addView(reason,Math.max(0,page.getChildCount()-4));
        reason.announceForAccessibility(reason.getText());
    }
    private void choose(Relay r){
        desk.resetPreviewContext();
        username="";current=r;approvals=0;lastBadge=0;managed=false;relayFilesystem=false;profile=new JSONObject();
        if(r==null)connect("",false);
        else{
            getSharedPreferences("relays",0).edit().remove("pending").apply();
            r.select();home(0);
        }
    }
    private void home(int index){tab=index;mode="home";location="";show();}
    private void browse(String path){mode="list";location=path;show();}
    private void browseFhs(String path){tab=0;mode="fhs-list";location=path;show();}
    private void fileFhs(String path){tab=0;mode="fhs-file";location=path;show();}

    private void file(String path){
        if(!ImagePreviewPolicy.mime(path).isEmpty()){desk.previewImage(current,path);return;}
        mode="file";location=path;show();
    }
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
            put(bar,icon("back",ink,lang("返回","Back"),this::onBackPressed),dp(48),dp(48),0);
            put(bar,trim(type(current.label,15,sub,true)),0,wrap,1);
        }
        refreshIcon=put(bar,new Symbol("refresh",ink),dp(48),dp(48),0);
        refreshIcon.setContentDescription(lang("刷新","Refresh"));
        hit(refreshIcon,0,24,this::refresh);
        put(bar,icon("menu",ink,lang("中继设置","Relay settings"),this::settings),dp(48),dp(48),0);
        nav=add(root,line(false));
        navigation();
        space(page,16);
        String heading=top?new String[]{lang("文件","Files"),lang("资源","Resources"),lang("通知与授权","Notifications")}[tab]:
                "resource".equals(mode)?resourceName:"tools".equals(mode)?lang("可用工具","Tools"):
                Directory.basename(location);
        if("list".equals(mode)){
            int split=location.lastIndexOf('/');
            String parent=split<=0?"/":location.substring(0,split);
            heading="/".equals(location)?lang("传统挂载根目录","Legacy mount root"):legacyTitle(parent,location,heading);
        }
        TextView header=title(page,heading);
        header.setMaxLines(3);header.setEllipsize(TextUtils.TruncateAt.END);
        if(!top && !"tools".equals(mode)){
            space(page,8);
            if(FhsLayout.listMode(mode)||FhsLayout.fileMode(mode))breadcrumbs(page,location);
            else {
                TextView path=text(page,location,13,sub,false);
                path.setTextIsSelectable(true);path.setMaxLines(4);
            }
        }
        space(page,16);
        if(top && tab==0){
            announcement=text(page,"",14,sub,false);
            announcement.setMaxLines(2);
            announcement.setEllipsize(TextUtils.TruncateAt.END);
            announcement.setPadding(0,0,0,dp(12));
            announcement.setVisibility(View.GONE);
            hit(announcement,0,8,()->RelayPanel.open(this,current));

        }
        if(FhsLayout.projected(mode)){
            text(page,lang("只读 Linux 目录 · 写入、编辑和执行需切换传统挂载","Read-only Linux layout · use legacy mounts for editing or execution"),13,sub,false);
            space(page,8);
        }else if("list".equals(mode)||"file".equals(mode))desk.actions(page,current,location,"file".equals(mode));
        if(FhsLayout.listMode(mode))directorySearch(page);
        content=add(page,line(true));
        activePage=new Page(current,tab,mode,location);
        sync(false);
    }
    private void breadcrumbs(LinearLayout parent,String path){
        HorizontalScrollView viewport=add(parent,new HorizontalScrollView(this));
        viewport.setHorizontalScrollBarEnabled(false);
        LinearLayout trail=line(false);
        viewport.addView(trail,new HorizontalScrollView.LayoutParams(wrap,wrap));
        List<String> prefixes=Directory.breadcrumbs(path);
        for(int i=0;i<prefixes.size();i++){
            String prefix=prefixes.get(i);
            if(i>0)put(trail,type("›",16,sub,false),wrap,wrap,0);
            String label=i==0?(FhsLayout.projected(mode)?lang("根目录","Root"):lang("传统根目录","Legacy root")):
                    FhsLayout.projected(mode)?Directory.basename(prefix):legacyTitle(prefixes.get(i-1),prefix,Directory.basename(prefix));
            TextView crumb=put(trail,type(label,14,
                    i+1==prefixes.size()?ink:blue,i+1==prefixes.size()),wrap,dp(48),0);
            crumb.setGravity(Gravity.CENTER);pad(crumb,10,0);
            crumb.setContentDescription(prefix);
            if(i+1<prefixes.size())hit(crumb,0,12,()->{
                if(FhsLayout.projected(mode)){if("/".equals(prefix))home(0);else browseFhs(prefix);}
                else browse(prefix);
            });
        }
        viewport.post(()->viewport.scrollTo(trail.getWidth(),0));
    }
    private void directorySearch(LinearLayout parent){
        EditText search=add(parent,input(lang("搜索此目录","Search this folder")));
        search.setContentDescription(lang("搜索此目录","Search this folder"));
        search.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        search.setImeOptions(EditorInfo.IME_ACTION_SEARCH);
        search.setOnEditorActionListener((v,action,event)->{
            if(action!=EditorInfo.IME_ACTION_SEARCH)return false;
            getSystemService(InputMethodManager.class).hideSoftInputFromWindow(v.getWindowToken(),0);
            return true;
        });
        search.addTextChangedListener(new TextWatcher(){
            @Override public void beforeTextChanged(CharSequence s,int start,int count,int after){}
            @Override public void onTextChanged(CharSequence s,int start,int before,int count){
                directoryQuery=s.toString();
                if(displayed!=null && content!=null && activePage!=null && activePage.current()
                        && FhsLayout.listMode(mode)){
                    content.removeAllViews();entries(content,displayed,false);
                }
            }
            @Override public void afterTextChanged(Editable s){}
        });
        space(parent,8);
    }
    private void refresh(){
        if(activePage==null || manual)return;
        if(submitting){note(lang("正在提交请求，请稍后刷新","Submitting a request. Refresh in a moment."));return;}
        manual=true;feedback++;badgeRequest++;lastBadge=0;
        refreshIcon.change("refresh",blue,lang("正在刷新","Refreshing"));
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
        String message=ok?lang("已刷新","Refreshed"):lang("刷新失败，点按重试","Refresh failed. Tap to retry");
        icon.animate().cancel();icon.setRotation(0f);
        icon.change(ok?"yes":"failed",ok?good:red,message);
        icon.announceForAccessibility(message);
        clock.postDelayed(()->{if(icon==refreshIcon && id==feedback)icon.change("refresh",ink,lang("刷新","Refresh"));},ok?1400:2400);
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
                    text(content,lang("正在读取…","Loading…"),14,sub,false);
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
                    hint=type(lang("暂时离线 · 显示上次内容","Offline · Last saved copy"),13,sub,false);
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
        if(s.info!=null&&s.info.optJSONObject("serverInfo")!=null)
            relayFilesystem="ssmcp-filesystem".equals(s.info.optJSONObject("serverInfo").optString("name"));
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
            username=box.optString("account");
            if(announcement!=null){
                String notice=box.optString("announcement","").trim();
                announcement.setVisibility(notice.isEmpty()?View.GONE:View.VISIBLE);
                announcement.setText(notice);
            }
            int count=0;
            JSONArray list=box.optJSONArray("requests");
            if(list!=null)Watch.reconcile(this,current,target.epoch,list);
            if(list!=null)for(int i=0;i<list.length();i++)if(Review.valid(list.optJSONObject(i)))count++;
            if(approvals!=count){approvals=count;navigation();}
        },ignored->{if(request==badgeRequest && approvals!=0){approvals=0;navigation();}});
    }
    private void navigation(){
        nav.removeAllViews();pad(nav,12,9);
        String[] names={lang("文件","Files"),lang("资源","Resources"),lang("通知","Notices")},icons={"folder","grid","shield"};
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
        Mcp.Diagnosis diagnosis=Mcp.diagnose(e);
        if(diagnosis==Mcp.Diagnosis.AUTH){
            add(body,button(lang("重新登录","Sign in again"),true,()->reconnect(current)));
            return;
        }
        if(e instanceof Mcp.HumanAction){
            add(body,button(lang("打开授权页","Open approval page"),true,()->openAccess(((Mcp.HumanAction)e).url)));
            space(body,10);
        }
        if(CompatibilityNotice.offerLegacyRoot(diagnosis,
                e instanceof Mcp.FhsUnavailable || (activePage!=null&&FhsLayout.manualLegacyRoot(activePage.screen,activePage.slot)))){
            // Explicit user choice only. A historical root-only relay may lack /_hosts.
            // Never reinterpret a failed projected path or retry an unauthorized action.
            add(body,button(lang("打开传统挂载根目录","Open legacy mount root"),false,()->browse("/")));
            space(body,10);
            if(managed&&!worker())add(body,button(lang("在网页查看目录及共享","Open web mounts and shares"),false,
                    ()->openAccess(current.portal(profile,"mounts"))));
            space(body,10);
        }
        add(body,button(lang("重试","Retry"),false,this::refresh));
        // A different account or fresh token cannot repair a transport,
        // certificate or protocol error. Keep the account recovery option
        // for ambiguous errors, and never send an automatic sign-in request.
        if(diagnosis==Mcp.Diagnosis.OTHER || diagnosis==Mcp.Diagnosis.PERMISSION){
            space(body,10);
            add(body,button(lang("重新登录","Sign in again"),false,()->reconnect(current)));
        }
    }
    private String deviceIcon(String name){
        String n=name.toLowerCase(Locale.ROOT);
        if(n.contains("phone")||n.contains("pixel")||n.contains("android"))return "phone";
        if(n.contains("server")||n.contains("relay")||n.contains("dmit"))return "relay";
        return "pc";
    }
    // Keep later batches in their section, ahead of All mounts or Protocol.
    private void paged(LinearLayout parent,JSONArray data,BiConsumer<LinearLayout,JSONObject> render){
        LinearLayout rows=data.length()>Directory.PAGE_SIZE?add(parent,line(true)):parent;
        appendRows(rows,data,0,render);
    }
    private void appendRows(LinearLayout rows,JSONArray data,int start,BiConsumer<LinearLayout,JSONObject> render){
        int end=Directory.appendPage(start,data.length(),i->{
            JSONObject item=data.optJSONObject(i);
            if(item!=null)render.accept(rows,item);
        });
        int left=data.length()-end;
        if(left==0)return;
        TextView more=add(rows,type(lang("显示更多 · 剩余 "+left+" 项","Show more · "+left+" left"),15,blue,true));
        more.setGravity(Gravity.CENTER);more.setMinHeight(dp(48));pad(more,8,10);
        hit(more,0,18,()->{
            int index=rows.indexOfChild(more);
            if(index<0)return;
            boolean keyboard=more.isFocused()&&!more.isInTouchMode();
            rows.removeViewAt(index);
            appendRows(rows,data,end,render);
            if(keyboard && index<rows.getChildCount())rows.getChildAt(index).requestFocus();
        });
    }
    private String legacyTitle(String parent,String path,String name){
        if(!relayFilesystem)return name;
        if(Directory.device(path))return name.startsWith("~")?name.substring(1):name;
        if(!"/".equals(parent))return name;
        switch(path){
            case "/_hosts":return lang("设备","Devices");
            case "/_host":return lang("主设备（传统快捷入口）","Primary device (legacy shortcut)");
            case "/_users":return lang("用户","Users");
            case "/_teams":return lang("用户组","Groups");
            case "/_shared":return lang("共享资源","Shared resources");
            case "/_skills":return Directory.skillsTitle(path,name);
            case "/_admin":return lang("管理资源","Administration");
            default:return name;
        }
    }
    private void layoutNotice(LinearLayout l,Snapshot s){
        CompatibilityNotice version=CompatibilityNotice.from(s.info,ReleaseReference.CORE);
        if(!version.nativeVersion.isEmpty()){
            text(l,lang("中继自报 Native 版本：","Relay-reported native version: ")+version.nativeVersion,12,sub,false);
        }else{
            text(l,lang("Native 核心版本未知或不适用。","Native core version is unknown or not applicable."),12,sub,false);
        }
        if(version.olderNative){
            text(l,lang("对端自报版本低于本应用配套核心（","Peer reports a native version older than the bundled core (")+
                    ReleaseReference.CORE+lang("）。建议尽快升级；保留现有授权操作。","). Upgrade soon; existing authorized operations remain available."),
                    14,ink,true);
        }
        if(version.protocol==CompatibilityNotice.Protocol.LEGACY){
            text(l,lang("正在使用旧版兼容协议，建议尽快升级中继。现有授权范围保持不变。",
                    "Using a legacy compatible protocol. Upgrade the relay soon; existing authorization still applies."),14,ink,true);
        }else if(version.protocol==CompatibilityNotice.Protocol.UNKNOWN){
            text(l,lang("协议版本未知，请刷新状态后核对。","Protocol version unknown. Refresh to check."),13,sub,false);
        }
        if(s.fhs){
            text(l,lang("Linux 目录 · 只读","Linux layout · read-only"),16,ink,true);
            text(l,lang("仅显示中继已开放的目录，个人目录不自动重复显示设备。共享资源可从网页或传统根目录浏览。","Only relay-provided directories appear; personal directories do not duplicate devices automatically. Browse shares through the web or legacy root."),13,sub,false);
        }else{
            text(l,lang("兼容模式 · 此中继未开放完整只读 Linux 目录","Compatibility mode · Full read-only Linux layout unavailable"),14,sub,true);
            if(version.protocol!=CompatibilityNotice.Protocol.LEGACY)
                text(l,lang("旧版中继建议尽快升级；已升级的中继请核对能力启用状态。现有授权操作保持可用。",
                        "For an older relay, upgrade soon; for an updated relay, check feature availability. Existing authorized operations remain available."),13,sub,false);
        }
        space(l,8);
        if(s.fhs||!s.single)row(l,"folder",lang("传统挂载根目录","Legacy mount root"),
                lang("现有文件与权限管理入口","Existing files and access management"),sub,()->browse("/"));
        if(managed&&!worker())row(l,"folder",lang("网页目录与共享","Web mounts and shared resources"),
                lang("打开中继网页导航","Open relay web navigation"),sub,()->openAccess(current.portal(profile,"mounts")));
        space(l,12);
    }
    private void readOnlyProperties(JSONObject item){
        LinearLayout l=line(true);
        text(l,Directory.name(item.optString("name"),item.optString("path")),23,ink,true);
        space(l,10);
        text(l,item.optString("path"),14,sub,false).setTextIsSelectable(true);
        text(l,lang("只读目录布局 · 权限 ","Read-only layout · Mode ")+item.optString("mode","—"),14,sub,false);
        String url=item.optString("access_url","");
        if(!url.isEmpty()&&!worker()){
            space(l,12);add(l,button(lang("查看原资源权限页","Open original resource access page"),false,()->openAccess(url)));
        }
        sheet(l);
    }
    private void entries(LinearLayout l,Snapshot s,boolean home){
        String parent=home?(s.fhs||s.single?"/":"/_hosts"):location;
        boolean scoped=!s.fhs&&Directory.scope(parent);
        JSONArray items=s.items;
        List<JSONObject> entries=new ArrayList<>();
        for(int i=0;i<items.length();i++){
            JSONObject entry=items.optJSONObject(i);
            if(entry!=null)entries.add(entry);
        }
        if(!home || scoped)items=new JSONArray(Directory.visible(entries,item->
                (s.fhs?Directory.name(item.optString("name"),item.optString("path")):legacyTitle(parent,item.optString("path"),Directory.name(item.optString("name"),item.optString("path")))),
                item->"directory".equals(item.optString("kind")),home?"":directoryQuery,scoped));
        int count=items.length();
        if(home)layoutNotice(l,s);
        if(home&&!s.fhs){
            LinearLayout summary=add(l,line(false));
            if(!s.single){
                View dot=put(summary,new View(this),dp(8),dp(8),0);
                dot.setBackground(box(good,5));space(summary,9);
            }
            put(summary,type(s.single?lang("当前挂载","This mount"):count+lang(" 台在线"," online"),14,sub,true),wrap,wrap,0);
            fill(summary);
            TextView action=put(summary,type(lang("授权新设备","Authorize a device"),14,blue,true),wrap,dp(46),0);
            action.setGravity(Gravity.CENTER);pad(action,10,0);hit(action,0,18,this::code);
            space(l,12);
        }
        if(!s.fhs && !home && !worker() && count>0){
            for(int i=0;i<count;i++){
                JSONObject item=items.optJSONObject(i);
                if(item!=null&&item.has("access_url")){
                    text(l,lang("长按项目管理访问权限","Press and hold to manage access"),13,sub,false);space(l,8);break;
                }
            }
        }
        if(count==0){
            text(l,home&&!s.single&&!s.fhs?lang("还没有设备在线","No devices online"):directoryQuery.trim().isEmpty()?
                    lang("此目录为空","Empty folder"):lang("没有匹配的项目","No matching items"),16,sub,false);return;
        }
        paged(l,items,(rows,item)->{
            String path=item.optString("path"),perms=item.optString("mode");
            boolean dir="directory".equals(item.optString("kind"));
            if(s.fhs){
                String name=Directory.name(item.optString("name"),path);
                String detail=dir?lang("目录","Folder"):item.has("size")?
                        android.text.format.Formatter.formatShortFileSize(Main.this,item.optLong("size")):lang("文件","File");
                LinearLayout row=row(rows,dir?"/mnt".equals(parent)?deviceIcon(name):"folder":"doc",name,
                        detail,dir?blue:sub,dir?()->browseFhs(path):()->fileFhs(path));
                row.setOnLongClickListener(v->{readOnlyProperties(item);return true;});
                return;
            }
            boolean host=home&&!s.single || "/_hosts".equals(location) || (dir && Directory.device(path));
            String name=Directory.name(item.optString("name"),path);
            boolean executable=!dir && Directory.executable(perms);
            String glyph=host?deviceIcon(name):dir?"folder":executable?"terminal":"doc";
            String detail=host?null:dir?lang("目录","Folder"):executable?lang("可执行挂载","Executable"):item.has("size")?
                    android.text.format.Formatter.formatShortFileSize(Main.this,item.optLong("size")):lang("文件","File");
            Runnable click=dir?()->browse(path):executable&&Workbench.interpreter(path)?()->desk.terminal(current,path):executable?()->properties(item):()->file(path);
            String title=legacyTitle(parent,path,name);
            if(scoped && dir && "$$skills".equals(name)){
                title=lang("本地技能（旧挂载）","Local skills (legacy mount)");
                detail=lang("独立共享目录","Separate share");
            }else if(scoped && dir && "_skills".equals(name)){
                detail=lang("中继技能","Relay skills");
            }else if(scoped && !dir && "AGENTS.md".equals(name)){
                detail=lang("使用指南","Instructions");
            }
            LinearLayout r=row(rows,glyph,title,detail,host||dir?blue:sub,click);
            r.setOnLongClickListener(v->{
                if(host&&dir)deviceSheet(item,name,path);else properties(item);return true;
            });
            if(host){
                r.setMinimumHeight(dp(76));
                View status=new View(Main.this);status.setBackground(box(good,6));
                r.addView(status,r.getChildCount()-1,new LinearLayout.LayoutParams(dp(7),dp(7)));
            }
        });
    }
    private void deviceSheet(JSONObject item,String name,String path){
        LinearLayout l=line(true);text(l,name,23,ink,true);space(l,14);Dialog d=sheet(l);
        row(l,"pc",lang("设备与会话","Device and sessions"),null,blue,()->{d.dismiss();RelayPanel.device(this,current,name);});
        row(l,"power",lang("后台进程","Background process"),null,sub,()->{d.dismiss();desk.device(current,path);});
        row(l,"lock",lang("访问权限","Access"),null,sub,()->{d.dismiss();properties(item);});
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
        space(l,12);text(l,lang("权限  ","Permissions  ")+item.optString("mode","—"),15,ink,false);
        if(!worker()){
            space(l,18);add(l,button(lang("查看中继权限页","Open relay permissions"),false,()->openAccess(current.portal(profile,"mounts"))));
        }
        sheet(l);
    }
    private void requestAccess(JSONObject item,JSONObject request){
        final Relay relay=current;
        if(busy || activePage==null || !activePage.current()){note(lang("正在更新，请稍后再试","Updating. Try again in a moment."));return;}
        busy=true;submitting=true;
        run(()->{
            JSONObject g=relay.grant();
            try(Mcp client=new Mcp(relay.endpoint,g.getString("access_token"),g.optString(AccountIdentity.FIELD,""))){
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
            text(l,lang("等待确认","Waiting for approval"),22,ink,true);space(l,12);
            text(l,action.optString("summary",item.optString("path")),15,ink,false);
            space(l,12);text(l,lang("中继要求在本站确认。批准前不会修改权限。","Confirm on the relay site to apply this change."),14,sub,false);space(l,18);
            TextView button=add(l,button(lang("核对请求","Review request"),true,()->{}));Dialog d=sheet(l);
            button.setOnClickListener(v->{d.dismiss();openAccess(action.optString("url"));});
        },e->{
            busy=false;submitting=false;
            LinearLayout l=line(true);text(l,lang("未完成请求","Request incomplete"),22,ink,true);space(l,12);
            text(l,error(e),15,sub,false);space(l,18);
            TextView button=add(l,button(lang("检查中继上的授权记录","Review grants on the relay"),false,()->{}));Dialog d=sheet(l);
            button.setOnClickListener(v->{d.dismiss();openAccess(item.optString("access_url"));});
        });
    }
    private void openAccess(String url){
        // Meter keeps a first-party browser session independent of the app's MCP grant.
        // Let its browser own cookies, prompts and TLS. No token or JS bridge is injected.
        if(!url.startsWith(current.origin+"/")){note(lang("授权页面与当前中继不匹配","Approval address does not match the current relay"));return;}
        openAccessTab(url,current.origin);
    }
    // This is browser-only: no app session or management token is exported.
    private void openAccessTab(String url,String origin){
        openAccessTab(url,origin,()->true);
    }
    private boolean allowBrowserLaunch(java.util.function.BooleanSupplier stillCurrent){
        if(stillCurrent.getAsBoolean())return true;
        note(lang("请求状态已变更，请刷新","Request changed. Refresh."));
        return false;
    }
    private void openAccessTab(String url,String origin,java.util.function.BooleanSupplier stillCurrent){
        if(!allowBrowserLaunch(stillCurrent))return;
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
                if(!allowBrowserLaunch(stillCurrent))return;
                returningFromAccess=true;startActivity(tabIntent);return;
            }catch(ActivityNotFoundException|SecurityException unavailable){returningFromAccess=false;}
        }
        showBrowserFallback(url,origin,stillCurrent);
    }
    private AlertDialog showBrowserFallback(String url,String origin,java.util.function.BooleanSupplier stillCurrent){
        return new AlertDialog.Builder(this).setTitle(lang("需要在中继确认","Confirm on the relay"))
                .setMessage(lang("当前浏览器不支持应用内标签。可以选择在浏览器中打开 ","Your browser does not support in-app tabs. You can open ")+origin+lang("。"," in your browser."))
                .setNegativeButton(lang("取消","Cancel"),null).setPositiveButton(lang("打开浏览器","Open browser"),(d,i)->{
                    if(!allowBrowserLaunch(stillCurrent))return;
                    returningFromAccess=true;browser(url);
                }).show();
    }
    private void preview(LinearLayout l,String value){
        TextView content=text(l,value.isEmpty()?lang("空文件","Empty file"):value,14,ink,false);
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
        if(s.shell)row(l,"terminal",lang("终端","Terminal"),"MCP Shell",blue,()->desk.terminal(current,""));
        if(s.shell)row(l,"folder",lang("挂载目录","Mounts"),lang("设备与共享资源","Devices and shared resources"),blue,()->home(0));
        if(s.tools.length()>0)row(l,"grid",lang("可用工具","Tools"),s.tools.length()+lang(" 项"," items"),sub,()->{mode="tools";show();});
        section(l,lang("MCP 资源","MCP resources"));
        if(s.items.length()==0){
            text(l,s.info.optJSONObject("capabilities").has("resources")?lang("暂无资源","No resources"):
                    s.shell?lang("此中继通过挂载目录提供资源。","Browse this relay through its mounts."):lang("此中继没有提供资源列表。","No resource list available."),15,sub,false);
        }else paged(l,s.items,(rows,item)->{
            String uri=item.optString("uri"),name=item.optString("name",uri);
            row(rows,"doc",name,item.optString("mimeType",uri),blue,()->{
                mode="resource";location=uri;resourceName=name;show();
            });
        });
        section(l,lang("协议","Protocol"));
        text(l,"MCP  "+s.info.optString("protocolVersion"),14,sub,false);
    }
    private void tools(LinearLayout l,JSONArray data){
        text(l,lang("查看中继提供的功能和参数。","Inspect relay tools and their parameters."),14,sub,false);space(l,12);
        paged(l,data,(rows,item)->{
            String name=item.optString("name");
            row(rows,"grid",name,item.optString("description"),sub,()->{
                LinearLayout d=line(true);text(d,name,22,ink,true);space(d,12);
                text(d,item.optString("description"),15,sub,false).setTextIsSelectable(true);
                section(d,lang("输入参数","Arguments"));
                preview(d,item.optString("inputSchema","{}"));sheet(d);
            });
        });
    }
    private boolean worker(){return profile.optString("issuer").endsWith("/client-oauth")
            || "worker".equals(profile.optString("kind"));}
    private void authorization(LinearLayout l){
        if(managed){
            queue=add(l,line(true));
            section(l,lang("资源授权通知","Resource access notices"));
            noticeQueue=add(l,line(true));
            reloadInbox();
        }else{
            text(l,lang("此中继需要在确认页完成审批。","This relay requires approval on its website."),15,sub,false);
        }
        section(l,lang("访问管理","Manage access"));
        row(l,"key",lang("输入设备码","Enter device code"),lang("核对新设备上的短码","Check the code on the new device"),blue,this::code);
        if(!worker())row(l,"folder",lang("管理资源权限","Manage resource access"),lang("选择挂载，长按查看或修改权限","Press and hold a mount to review access"),sub,
                ()->{tab=0;browse("/_hosts");});
        if(managed)row(l,"bell",lang("审批通知","Approval alerts"),notificationState(),sub,this::notifySheet);
    }
    private boolean ownerNoticeContext(Page target,Relay relay){
        return visible && !gate.blocked() && activePage==target && current!=null
                && current.id.equals(relay.id) && target.current() && relay.current(target.epoch)
                && !isFinishing() && !isDestroyed();
    }
    private void openOwnerNotice(Page target,Relay relay,String url,long expires){
        // A delayed fallback dialog must not outlive the exact account, page,
        // app lifecycle, lock or approval expiry. The browser still owns
        // its own authentication and explicit human confirmation.
        openAccessTab(url,relay.origin,ownerNoticeGuard(target,relay,url,expires));
    }
    private java.util.function.BooleanSupplier ownerNoticeGuard(Page target,Relay relay,String url,long expires){
        return ()->ownerNoticeContext(target,relay) && (expires==0
                ?url.equals(relay.origin+"/account/grants") || url.equals(relay.origin+"/account/notifications")
                :expires>Relay.now() && OwnerNotice.reviewLink(relay.origin,url));
    }
    private void ownGrantLink(LinearLayout l,Page target,Relay relay){
        row(l,"lock",lang("我的授权与撤销","My grants and revocation"),lang("在中继核对并确认撤销","Review and confirm revocation on the relay"),sub,
                ()->openOwnerNotice(target,relay,relay.origin+"/account/grants",0));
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
            nativeNoticeIds.clear();
            if(raw!=null)for(int i=0;i<raw.length();i++){
                JSONObject req=raw.optJSONObject(i);
                if(!Review.valid(req))continue;
                items.put(req);
                if("tap".equals(req.optString("mode")) && req.optString("id").matches("[a-f0-9]{32}"))
                    nativeNoticeIds.add(req.optString("id"));
            }
            String account=box.optString("account");
            String signature=account+"\n"+items;
            if(visible)clock.postDelayed(refreshInbox,20000);
            if(!signature.equals(inboxText)){
                inboxText=signature;
                l.removeAllViews();approvals=0;
                username=account;
                TextView owner=text(l,account.isEmpty()?r.label:account,14,sub,true);
                if(!account.isEmpty())hit(owner,0,10,()->RelayPanel.copy(this,account));
                space(l,18);
                for(int i=0;i<items.length();i++){
                    JSONObject req=items.optJSONObject(i);
                    if(!Review.valid(req))continue;
                    approvals++;
                    boolean number="number".equals(req.optString("mode"));
                    row(l,number?"key":"shield",req.optString("title"),req.optString("detail"),blue,()->{returningFromAccess=true;Review.open(this,r,req);});
                }
                if(approvals==0)row(l,"yes",lang("暂无待审批请求","No pending requests"),null,good,null);
                navigation();
            }
            // Render the legacy, already-authorized approvals immediately.
            // Optional notices must never hold up this list or its Watch IPC.
            if(!account.equals(noticeAccount)){
                noticeAccount=account;noticeText=null;noticeRequest++;noticeLoading=false;
                if(noticeQueue!=null)noticeQueue.removeAllViews();
            }
            reloadNotices(r,target,account);
        },e->{
            busy=false;refreshed(false);inboxText=null;l.removeAllViews();approvals=0;navigation();
            noticeRequest++;noticeLoading=false;noticeAccount="";noticeText=null;nativeNoticeIds.clear();
            if(noticeQueue!=null){
                noticeQueue.removeAllViews();
                text(noticeQueue,lang("资源通知暂不可用","Resource notices unavailable"),14,sub,false);
            }
            if(visible)clock.postDelayed(refreshInbox,30000);
            row(l,"refresh",error(e),lang("点按重试","Tap to retry"),red,this::reloadInbox);
        });
    }
    private void reloadNotices(Relay r,Page target,String account){
        if(noticeQueue==null || noticeLoading || !ownerNoticeContext(target,r))return;
        LinearLayout l=noticeQueue;int request=++noticeRequest;
        noticeLoading=true;
        if(l.getChildCount()==0)text(l,lang("正在读取资源通知…","Loading resource notices…"),14,sub,false);
        run(()->r.notifications(target.epoch),notices->{
            if(request!=noticeRequest)return;
            noticeLoading=false;
            if(!ownerNoticeContext(target,r) || l!=noticeQueue || !account.equals(noticeAccount))return;
            renderNotices(l,r,target,account,notices);
        },error->{
            if(request!=noticeRequest)return;
            noticeLoading=false;
            if(!ownerNoticeContext(target,r) || l!=noticeQueue || !account.equals(noticeAccount))return;
            noticeText=null;l.removeAllViews();
            row(l,"refresh",lang("资源通知暂不可用","Resource notices unavailable"),lang("点按重试","Tap to retry"),red,
                    ()->reloadNotices(r,target,account));
        });
    }
    private void renderNotices(LinearLayout l,Relay r,Page target,String account,JSONObject notices){
        // Byte-identical replies may cross an expiry boundary in background.
        StringBuilder expiryState=new StringBuilder();
        JSONArray entries=notices==null?null:notices.optJSONArray("notifications");
        if(entries!=null)for(int i=0;i<Math.min(entries.length(),100);i++){
            JSONObject item=entries.optJSONObject(i);
            expiryState.append(item!=null && item.optLong("expires_at")>Relay.now()?'1':'0');
        }
        String signature=account+"\n"+notices+"\n"+new java.util.TreeSet<>(nativeNoticeIds)+"\n"+expiryState;
        if(signature.equals(noticeText))return;
        noticeText=signature;l.removeAllViews();
        if(notices==null){
            text(l,lang("此中继尚未提供资源通知列表。原有审批仍可使用。","This relay does not yet provide resource notices. Existing approvals remain available."),14,sub,false);
            return;
        }
        if(account.isEmpty() || !account.equals(notices.optString("account")) || entries==null){
            text(l,lang("资源通知格式不可用","Resource notices unavailable"),14,sub,false);
            return;
        }
        if(notices.has("in_app_enabled") && Boolean.FALSE.equals(notices.opt("in_app_enabled"))){
            text(l,lang("已在中继关闭应用内资源通知；原有审批保持可用。","In-app resource notices are disabled on this relay. Existing approvals remain available."),14,sub,false);
            row(l,"web",lang("中继通知设置","Relay notification settings"),null,sub,
                    ()->openOwnerNotice(target,r,r.origin+"/account/notifications",0));
            ownGrantLink(l,target,r);
            return;
        }
        int shown=0,duplicates=0;
        for(int i=0;i<Math.min(entries.length(),100);i++){
            JSONObject item=entries.optJSONObject(i);
            if(item==null || !OwnerNotice.valid(item.optString("kind"),item.optString("status"),
                    item.optString("title"),item.optLong("expires_at")))continue;
            String status=item.optString("status"),title=item.optString("title"),url=item.optString("review_url","");
            boolean pending="pending".equals(status) && item.optLong("expires_at")>Relay.now();
            String id=OwnerNotice.actionId(r.origin,url);
            // Keep the native human Review when the exact same pending
            // resource action is also in the notice projection.
            if(pending && id!=null && nativeNoticeIds.contains(id)){duplicates++;continue;}
            String detail=pending?lang("等待确认","Pending review"):"expired".equals(status)||"pending".equals(status)
                    ?lang("已过期","Expired"):lang("已处理","Handled");
            ++shown;
            row(l,"shield",title,detail,pending?blue:sub,pending&&id!=null?
                    ()->openOwnerNotice(target,r,url,item.optLong("expires_at")):null);
        }
        if(duplicates>0)text(l,lang("可直接审批的资源请求已列在上方。","Requests available for native approval are listed above."),13,sub,false);
        if(shown==0 && duplicates==0)text(l,lang("当前没有可显示的资源通知","No resource notices to show"),14,sub,false);
        if(notices.optBoolean("has_more"))text(l,lang("更多记录可在中继查看","More items on the relay"),13,sub,false);
        row(l,"web",lang("中继通知页面","Relay notification page"),null,sub,
                ()->openOwnerNotice(target,r,r.origin+"/account/notifications",0));
        text(l,lang("此列表显示中继当前可用记录，并非永久历史。","This list shows records currently retained by the relay, not permanent history."),13,sub,false);
        ownGrantLink(l,target,r);
    }
    private void code(){
        LinearLayout l=line(true);
        String issuer=current.portal(profile,"device");
        text(l,lang("授权新设备","Authorize a device"),23,ink,true);space(l,10);
        text(l,lang("当前授权页：","Current approval page: ")+issuer,14,sub,false);
        space(l,22);
        EditText value=add(l,input(lang("XXXX-XXXX 或授权链接","XXXX-XXXX or approval link")));
        value.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        value.setSingleLine(true);
        value.setImeOptions(EditorInfo.IME_ACTION_GO|EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        value.setFilters(new InputFilter[]{new InputFilter.LengthFilter(1024)});
        value.setTextSize(16);value.setTypeface(Typeface.MONOSPACE);
        space(l,10);
        text(l,lang("优先粘贴新设备完整授权链接。手动输入短码时，必须选择签发该码的中继，且新设备仍在等待授权。",
                "Prefer pasting the full link. A short code works only on its issuing relay while the new device is awaiting approval."),14,sub,false);
        space(l,22);
        TextView go=add(l,button(lang("继续","Continue"),true,()->{}));Dialog d=sheet(l);
        Runnable submit=()->{
            DeviceApproval request;
            try{request=DeviceApproval.parse(value.getText().toString(),issuer);}
            catch(IllegalArgumentException invalid){
                value.setError(lang("请粘贴完整 HTTPS 授权链接或输入有效的 8 位短码",
                        "Paste a complete HTTPS approval link or enter a valid eight-character code"));return;
            }
            if(request.differentIssuer){
                // A complete link may target another issuer, e.g. the hosted relay.
                // Do not silently send it to the selected relay or inject a token.
                new AlertDialog.Builder(this).setTitle(lang("此链接来自其他授权页","Different authorization page"))
                        .setMessage(lang("请在新设备上核对以下授权地址后继续：","Confirm the address on the new device before continuing: ")+
                                "\n"+request.origin+request.path)
                        .setNegativeButton(lang("取消","Cancel"),null)
                        .setPositiveButton(lang("打开授权链接","Open approval link"),(a,i)->{d.dismiss();openAccessTab(request.url,request.origin);}).show();
                return;
            }
            d.dismiss();openAccessTab(request.url,request.origin);
        };
        go.setOnClickListener(v->submit.run());
        value.setOnEditorActionListener((v,action,event)->{
            if(action==EditorInfo.IME_ACTION_GO){submit.run();return true;}return false;
        });
        value.requestFocus();value.postDelayed(()->getSystemService(InputMethodManager.class).showSoftInput(value,0),190);
    }
    private void switcher(){
        LinearLayout l=line(true);text(l,lang("切换账户","Switch account"),23,ink,true);space(l,16);
        Dialog d=sheet(l);
        for(Relay r:Relay.all(this)){
            boolean selected=current.id.equals(r.id);
            row(l,selected?"yes":"relay",r.label,r.endpoint,selected?blue:sub,()->{
                d.dismiss();choose(r);
            });
        }
        space(l,18);
        add(l,button(lang("添加另一个账户","Add another account"),true,()->{d.dismiss();connectAccount(current.endpoint,false,null,true,"");}));
        add(l,button(lang("添加中继","Add a relay"),false,()->{d.dismiss();connect("",false);}));
    }
    private void preferences(){
        LinearLayout l=line(true);text(l,lang("偏好设置","Preferences"),23,ink,true);
        Dialog d=sheet(l);
        SharedPreferences prefs=getSharedPreferences("appearance",0);
        space(l,14);
        row(l,"palette",lang("主题","Theme"),AppTheme.current(this).description(this),blue,()->{
            d.dismiss();new ThemeSheet(this);
        });
        section(l,lang("语言","Language"));
        choices(l,d,prefs,"language",new String[]{lang("跟随系统","System"),"简体中文","English"});
        space(l,20);
        row(l,"lock",lang("应用锁","App lock"),AppLock.description(this),blue,()->{d.dismiss();gate.configure();});
    }
    private void choices(LinearLayout l,Dialog d,SharedPreferences prefs,String key,String[] labels){
        int selected=prefs.getInt(key,0);
        LinearLayout group=add(l,line(false));group.setBackground(box(soft,22));pad(group,4,4);
        for(int i=0;i<labels.length;i++){
            final int value=i;
            TextView t=put(group,type(labels[i],14,i==selected?blue:sub,true),0,dp(44),1);
            t.setSelected(i==selected);t.setGravity(Gravity.CENTER);
            hit(t,i==selected?panel:0,20,()->{
                if(selected==value)return;
                prefs.edit().putInt(key,value).apply();d.dismiss();recreate();
            });
        }
    }
    private void settings(){
        LinearLayout l=line(true);
        text(l,current.label,23,ink,true);space(l,8);
        text(l,current.endpoint,14,sub,false).setTextIsSelectable(true);space(l,18);
        Dialog d=sheet(l);
        if(!username.isEmpty()){
            TextView account=text(l,username,16,blue,true);pad(account,0,8);
            hit(account,0,10,()->RelayPanel.copy(this,username));
        }
        row(l,"user",lang("账户与管理","Account and management"),null,blue,()->{d.dismiss();RelayPanel.open(this,current);});
        row(l,"terminal",lang("终端","Terminal"),null,sub,()->{d.dismiss();desk.terminal(current,"");});
        row(l,"phone",lang("本机服务","Local service"),null,sub,()->{d.dismiss();new ServiceSheet(this,current);});
        row(l,"settings",lang("偏好设置","Preferences"),null,sub,()->{d.dismiss();preferences();});
        row(l,"key",lang("管理通行密钥","Manage passkeys"),null,sub,()->{
            d.dismiss();Relay r=current;run(r::grant,g->{
                if(g.optBoolean("passkeys"))browser(r.origin+("/client-oauth".equals(g.optString("issuer").replace(r.origin,""))?"/account/admin":"/account/passkeys"));
                else if(g.optBoolean("delegated_passkeys"))note(lang("请在身份提供方的账户设置中管理通行密钥","Manage passkeys in your identity provider’s account settings"));
                else note(lang("中继未声明此能力，请更新中继后重新登录","Update the relay and sign in again to manage passkeys"));
            },e->note(error(e)));
        });
        row(l,"relay",lang("账户列表","Accounts"),null,blue,()->{d.dismiss();switcher();});
        row(l,"doc",lang("修改本机名称","Rename local account"),null,sub,()->{
            d.dismiss();LinearLayout edit=line(true);text(edit,lang("中继名称","Relay name"),22,ink,true);space(edit,18);
            EditText name=add(edit,input(lang("中继名称","Relay name")));
            name.setFilters(new InputFilter[]{new InputFilter.LengthFilter(42)});
            name.setText(current.label);name.selectAll();
            space(edit,18);TextView save=add(edit,button(lang("保存","Save"),true,()->{}));Dialog dialog=sheet(edit);
            save.setOnClickListener(v->{
                current.rename(name.getText().toString());current=Relay.find(this,current.id);dialog.dismiss();show();
            });
        });
        if(managed||Watch.enabled(this))row(l,"bell",lang("审批通知","Approval alerts"),notificationState(),sub,()->{d.dismiss();notifySheet();});
        row(l,"web",lang("打开中继网页","Open relay website"),null,sub,()->{d.dismiss();browser(current.origin+"/");});
        row(l,"refresh",lang("应用更新","App updates"),null,sub,()->{d.dismiss();new UpdateSheet(this);});
        row(l,"key",lang("重新登录","Sign in again"),null,sub,()->{d.dismiss();reconnect(current);});
        row(l,"lock",lang("移除此账户","Remove account"),null,red,()->{d.dismiss();remove();});
    }
    private void remove(){
        new AlertDialog.Builder(this).setTitle(lang("从手机移除 ","Remove from this phone · ")+current.label+"？")
            .setMessage(lang("只清除此账户的本机登录及通知，其他账户保持登录。","Remove only this account’s local sign-in and notifications. Other accounts remain signed in."))
            .setNegativeButton(lang("取消","Cancel"),null).setPositiveButton(lang("移除","Remove"),(d,n)->{
                Relay old=current;reset();
                run(()->{store.invalidate(old,old.cacheEpoch());old.remove();Watch.clear(this,old);return Relay.all(this);},all->{
                    if(all.isEmpty())Watch.stop(this);
                    choose(all.isEmpty()?null:all.get(0));
                },e->{note(error(e));show();});
            }).show();
    }
    private String notificationState(){
        return !Watch.enabled(this)?lang("已关闭","Off"):Watch.allowed(this)?lang("有新请求时提醒","Notify me about new requests"):lang("系统通知已关闭","System notifications disabled");
    }
    private void enableNotifications(){
        if(!Watch.start(this))note(lang("未能开启提醒，请检查系统通知权限","Check your system notification permissions"));
        delayedUpdate();
    }
    private void notifySheet(){
        boolean on=Watch.enabled(this);
        LinearLayout l=line(true);text(l,lang("审批通知","Approval alerts"),23,ink,true);space(l,12);
        text(l,lang("仅在有新审批请求时通知你。系统定期检查已授权的中继，短时请求可能在提醒前过期。","Android checks periodically. Short requests may expire before you receive an alert."),15,sub,false);
        space(l,20);TextView toggle=add(l,button(on?lang("关闭通知","Disable notifications"):lang("开启通知","Enable notifications"),true,()->{}));
        TextView settings=Watch.allowed(this)?null:add(l,button(lang("系统通知设置","System notification settings"),false,()->{}));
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
        else if(id==5)note(lang("未开启通知，可在授权页查看请求","Notifications off. Check the Approvals page."));
    }
}
