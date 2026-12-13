package app.ssmcp.relay;

import android.content.res.Configuration;
import android.graphics.Typeface;
import android.view.*;
import android.widget.*;

/** The app lock and the command review share one floating, secure activity window. */
final class SudoCard extends ScrollView {
    private final Surface host;
    private final LinearLayout body;
    private final int width,limit;

    SudoCard(Surface host){
        super(host);
        this.host=host;
        Configuration screen=getResources().getConfiguration();
        width=host.dp(Math.min(400,Math.max(1,screen.screenWidthDp-40)));
        limit=host.dp(screen.screenHeightDp*.78f);
        setBackground(host.box(host.panel,26));
        setClipToOutline(true);
        setOverScrollMode(OVER_SCROLL_IF_CONTENT_SCROLLS);
        body=host.line(true);
        host.pad(body,22,22);
        addView(body);
    }

    void sizeWindow(){
        Window window=host.getWindow();
        window.addFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND);
        window.setDimAmount(.30f);
        window.setGravity(Gravity.CENTER);
        window.setLayout(width,host.wrap);
    }

    @Override protected void onMeasure(int w,int h){
        int max=MeasureSpec.getMode(h)==MeasureSpec.UNSPECIFIED?limit:Math.min(limit,MeasureSpec.getSize(h));
        super.onMeasure(w,MeasureSpec.makeMeasureSpec(max,MeasureSpec.AT_MOST));
    }

    private void heading(String icon,String title){
        body.removeAllViews();
        LinearLayout brand=host.add(body,host.line(false));
        host.put(brand,host.new Symbol(icon,host.blue),host.dp(19),host.dp(19),0);
        host.space(brand,8);
        host.text(brand,"SSMCP  /  sudo",13,host.blue,true);
        host.space(body,14);
        host.text(body,title,21,host.ink,true).setAccessibilityHeading(true);
    }

    void checking(){
        heading("shield",host.lang("正在核对命令…","Checking command…"));
    }

    void locked(Runnable unlock,Runnable close){
        heading("lock",host.lang("解锁后查看命令","Unlock to review the command"));
        actions(host.lang("关闭","Close"),close,host.lang("解锁 SSMCP","Unlock SSMCP"),unlock);
    }

    void review(String command,String mode,Runnable verify,Runnable deny){
        heading("shield",host.lang("允许以 root 运行？","Run as root?"));
        host.space(body,14);
        TextView argv=host.text(body,command,14,host.ink,false);
        argv.setTextDirection(View.TEXT_DIRECTION_LTR);
        argv.setTypeface(Typeface.MONOSPACE);
        argv.setBackground(host.box(host.soft,14));
        host.pad(argv,14,13);
        host.space(body,10);
        String detail="biometric".equals(mode)?host.lang("生物识别","Biometrics"):
                "credential".equals(mode)?host.lang("锁屏凭据","Screen lock"):host.lang("设备验证","Device verification");
        host.text(body,detail+host.lang(" · 仅限本次命令"," · This command only"),13,host.sub,false);
        actions(host.lang("拒绝","Deny"),deny,host.lang("验证并允许一次","Verify and allow once"),verify);
    }

    private void actions(String cancel,Runnable dismiss,String confirm,Runnable proceed){
        host.space(body,20);
        TextView no=host.button(cancel,false,dismiss);
        TextView yes=host.button(confirm,true,proceed);
        yes.setFilterTouchesWhenObscured(true);
        no.setMinimumWidth(host.dp(76));
        no.measure(0,0);
        yes.measure(0,0);
        int available=width-body.getPaddingLeft()-body.getPaddingRight();
        if(no.getMeasuredWidth()+host.dp(10)+yes.getMeasuredWidth()<=available){
            LinearLayout row=host.add(body,host.line(false));
            host.put(row,no,host.wrap,host.wrap,0);
            host.space(row,10);
            host.put(row,yes,0,host.wrap,1);
        }else{
            host.add(body,yes);
            host.space(body,10);
            host.add(body,no);
        }
    }
}
