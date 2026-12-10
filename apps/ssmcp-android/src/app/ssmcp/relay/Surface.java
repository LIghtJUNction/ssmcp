package app.ssmcp.relay;

import android.animation.ValueAnimator;
import android.app.*;
import android.content.*;
import android.content.res.ColorStateList;
import android.content.res.Configuration;
import android.graphics.*;
import android.graphics.drawable.*;
import android.os.*;
import android.text.*;
import android.view.*;
import android.view.animation.PathInterpolator;
import android.widget.*;
import java.io.IOException;
import java.net.*;

/** Layout primitives shared by the app and the notification review sheet. */
abstract class Surface extends Activity {
    int bg,ink,sub,blue,tint,hair,panel,good,red,soft;
    boolean dark;
    final int wrap=-2, full=-1;
    final PathInterpolator settle=new PathInterpolator(.2f,0,0,1);
    @Override protected void onCreate(Bundle state){
        super.onCreate(state);
        dark=(getResources().getConfiguration().uiMode&Configuration.UI_MODE_NIGHT_MASK)==Configuration.UI_MODE_NIGHT_YES;
        bg=color("FAFAF8","101114"); ink=color("14191F","F5F5F3"); sub=color("596471","ADB4C1");
        blue=color("215BE3","9ABBFF"); tint=color("E6EEFF","21355A");
        soft=color("EFF1F2","22252B"); hair=color("E3E6E9","2C3036"); panel=color("FFFFFF","191B20");
        good=color("007D61","5BD8AE"); red=color("B4282C","FF9C95");
    }
    int color(String light,String night){return Color.parseColor("#"+(dark?night:light));}
    int dp(float v){return Math.round(v*getResources().getDisplayMetrics().density);}
    LinearLayout line(boolean vertical) {
        LinearLayout l=new LinearLayout(this);
        l.setOrientation(vertical?LinearLayout.VERTICAL:LinearLayout.HORIZONTAL);
        if(!vertical)l.setGravity(Gravity.CENTER_VERTICAL);
        return l;
    }
    <T extends View> T put(LinearLayout l,T child,int width,int height,float weight){
        l.addView(child,new LinearLayout.LayoutParams(width,height,weight));return child;
    }
    <T extends View> T add(LinearLayout l,T child){return put(l,child,full,wrap,0);}
    void space(LinearLayout l,int n){put(l,new Space(this),dp(n),dp(n),0);}
    void fill(LinearLayout l){put(l,new Space(this),0,0,1);}
    void pad(View v,int x,int y){v.setPadding(dp(x),dp(y),dp(x),dp(y));}
    TextView type(String s,float size,int color,boolean medium){
        TextView v=new TextView(this);
        v.setText(s); v.setTextColor(color);v.setTextSize(size);
        v.setTypeface(Typeface.create(medium?"sans-serif-medium":"sans-serif",Typeface.NORMAL));
        v.setIncludeFontPadding(false);
        if(size>=26)v.setLetterSpacing(-.04f);
        v.setLineSpacing(dp(2),1);
        return v;
    }
    TextView text(LinearLayout l,String s,float size,int color,boolean medium){
        return add(l,type(s,size,color,medium));
    }
    TextView title(LinearLayout l,String s){
        TextView t=text(l,s,33,ink,true);
        t.setAccessibilityHeading(true);return t;
    }
    void section(LinearLayout l,String s){
        space(l,26);TextView t=text(l,s,13,sub,true);t.setAccessibilityHeading(true);space(l,8);
    }
    TextView trim(TextView v){v.setSingleLine(true);v.setEllipsize(TextUtils.TruncateAt.END);return v;}
    GradientDrawable box(int c,int radius){
        GradientDrawable b=new GradientDrawable();b.setColor(c);b.setCornerRadius(dp(radius));return b;
    }
    void hit(View v,int c,int radius,Runnable action){
        v.setBackground(new RippleDrawable(ColorStateList.valueOf(dark?0x28FFFFFF:0x18002673),box(c,radius),box(ink,radius)));
        v.setFocusable(true);v.setOnClickListener(a->action.run());
    }
    TextView button(String s,boolean primary,Runnable action){
        TextView v=type(s,16,primary?(dark?bg:Color.WHITE):blue,true);
        v.setGravity(Gravity.CENTER);v.setMinHeight(dp(53));pad(v,16,12);
        hit(v,primary?blue:tint,28,action);return v;
    }
    EditText input(String hint){
        EditText e=new EditText(this);
        e.setHint(hint);e.setHintTextColor(sub);e.setTextColor(ink);e.setTextSize(16);
        e.setSingleLine(true);e.setBackground(box(soft,16));e.setMinHeight(dp(56));pad(e,17,12);
        e.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
        e.setSaveEnabled(false);return e;
    }
    View icon(String name,int color,String label,Runnable action){
        View g=new Symbol(name,color);g.setContentDescription(label);
        g.setMinimumWidth(dp(48));g.setMinimumHeight(dp(48));
        hit(g,0,24,action);return g;
    }
    LinearLayout row(LinearLayout list,String image,String name,String detail,int c,Runnable action){
        LinearLayout r=add(list,line(false));r.setMinimumHeight(dp(66));pad(r,0,9);
        Symbol g=put(r,new Symbol(image,c),dp(44),dp(44),0);
        g.setBackground(box(c==blue?tint:soft,16));
        space(r,14);
        LinearLayout copy=put(r,line(true),0,wrap,1);
        trim(text(copy,name,16.5f,ink,true));
        if(detail!=null && !detail.isEmpty()){
            space(copy,4);TextView desc=text(copy,detail,13,sub,false);
            desc.setMaxLines(2);desc.setEllipsize(TextUtils.TruncateAt.END);
        }
        if(action!=null) {
            put(r,new Symbol("next",sub),dp(26),dp(30),0);
            hit(r,0,15,action);
        }
        return r;
    }
    void enter(View v){
        if(!ValueAnimator.areAnimatorsEnabled())return;
        v.setAlpha(.46f);v.setTranslationY(dp(7));
        v.animate().alpha(1).translationY(0).setDuration(210).setInterpolator(settle).start();
    }
    Dialog sheet(LinearLayout inner){
        Dialog d=new Dialog(this,android.R.style.Theme_Material_Dialog_NoActionBar);
        Window w=d.getWindow();
        w.setBackgroundDrawable(new ColorDrawable(0));w.setGravity(Gravity.BOTTOM);
        w.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        w.setDimAmount(.36f);
        ScrollView scroll=new ScrollView(this);
        scroll.setBackground(box(panel,28));scroll.addView(inner);
        inner.setPadding(dp(24),dp(27),dp(24),dp(26));
        FrameLayout frame=new FrameLayout(this);pad(frame,10,10);
        frame.addView(scroll,new FrameLayout.LayoutParams(full,wrap));
        d.setContentView(frame);
        d.show();
        int width=Math.min(getResources().getDisplayMetrics().widthPixels,dp(520));
        w.setLayout(width,wrap);enter(scroll);
        return d;
    }
    void note(String s){Toast.makeText(this,s,Toast.LENGTH_SHORT).show();}
    String error(Throwable t){
        if(t instanceof UnknownHostException)return "找不到中继，请检查地址和网络";
        if(t instanceof SocketTimeoutException)return "连接超时，请稍后重试";
        if(t instanceof javax.net.ssl.SSLException)return "无法验证中继证书";
        if(t instanceof ConnectException)return "暂时连不上中继";
        String m=t.getMessage();
        if(t instanceof IOException && m!=null && m.length()<210 && !m.contains("Bearer ")) return m;
        return "暂时无法完成，请刷新重试";
    }

    /** A signal travels on the S-shaped route only while its request is alive. */
    final class Route extends View {
        final boolean busy;
        final Paint p=new Paint(Paint.ANTI_ALIAS_FLAG);
        ValueAnimator animation;
        float phase;
        Route(boolean busy){
            super(Surface.this);this.busy=busy;
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        }
        @Override protected void onAttachedToWindow(){
            super.onAttachedToWindow();
            if(busy && ValueAnimator.areAnimatorsEnabled()){
                animation=ValueAnimator.ofFloat(0f,1f);
                animation.setDuration(1350);animation.setRepeatCount(-1);
                animation.setInterpolator(new android.view.animation.LinearInterpolator());
                animation.addUpdateListener(a->{phase=(float)a.getAnimatedValue();invalidate();});
                animation.start();
            }
        }
        @Override protected void onDetachedFromWindow(){
            if(animation!=null)animation.cancel();
            super.onDetachedFromWindow();
        }
        @Override protected void onDraw(Canvas canvas){
            float k=Math.min(getWidth()/300f,getHeight()/166f);
            canvas.translate(getWidth()/2f,getHeight()/2f);canvas.scale(k,k);
            p.setColor(hair);p.setStyle(Paint.Style.FILL);
            for(int x=-9;x<=9;x++)for(int y=-5;y<=5;y++)
                if(Math.abs(x)+Math.abs(y)<13)canvas.drawCircle(x*15,y*15,1.15f,p);
            Path route=new Path();route.moveTo(-76,45);route.lineTo(21,45);
            route.cubicTo(52,45,52,0,21,0);route.lineTo(-21,0);
            route.cubicTo(-52,0,-52,-45,-21,-45);route.lineTo(76,-45);
            p.setStrokeCap(Paint.Cap.ROUND);p.setStyle(Paint.Style.STROKE);
            p.setStrokeWidth(14);p.setColor(tint);canvas.drawPath(route,p);
            p.setColor(blue);p.setStrokeWidth(5.6f);canvas.drawPath(route,p);
            p.setStyle(Paint.Style.FILL);
            for(int i=-1;i<=1;i+=2){
                p.setColor(bg);canvas.drawCircle(i*76,-i*45,17,p);
                p.setColor(i<0?ink:blue);canvas.drawCircle(i*76,-i*45,12,p);
                p.setColor(bg);canvas.drawCircle(i*76,-i*45,5,p);
            }
            if(busy) {
                float[] pt=new float[2];PathMeasure pm=new PathMeasure(route,false);
                pm.getPosTan(phase*pm.getLength(),pt,null);
                p.setColor(bg);canvas.drawCircle(pt[0],pt[1],11,p);
                p.setColor(good);canvas.drawCircle(pt[0],pt[1],7,p);
            }
        }
    }

    final class Symbol extends View {
        final String name;final Paint p=new Paint(Paint.ANTI_ALIAS_FLAG);
        Symbol(String n,int c){
            super(Surface.this);name=n;
            p.setColor(c);p.setStyle(Paint.Style.STROKE);p.setStrokeWidth(1.75f);
            p.setStrokeJoin(Paint.Join.ROUND);p.setStrokeCap(Paint.Cap.ROUND);
        }
        void lines(Canvas c,float... a){
            for(int i=2;i<a.length;i+=2)c.drawLine(a[i-2],a[i-1],a[i],a[i+1],p);
        }
        @Override public void onDraw(Canvas c){
            float s=Math.min(dp(24),Math.min(getHeight(),getWidth()))/24f;
            c.translate(getWidth()/2f-12*s,getHeight()/2f-12*s);c.scale(s,s);
            switch(name){
                case "down":lines(c,7,10,12,15,17,10);break;
                case "next":lines(c,10,7,15,12,10,17);break;
                case "back":lines(c,10,5,3,12,10,19);lines(c,3,12,21,12);break;
                case "add":lines(c,5,12,19,12);lines(c,12,5,12,19);break;
                case "yes":lines(c,4,12,10,18,20,6);break;
                case "refresh":c.drawArc(4,4,20,20,-80,290,false,p);lines(c,13,2,17,5,13,9);break;
                case "menu":for(int i=5;i<20;i+=7)c.drawCircle(i,12,1,p);break;
                case "phone":c.drawRoundRect(6,2,18,22,3,3,p);lines(c,11,19,13,19);break;
                case "pc":c.drawRoundRect(2,4,22,17,2,2,p);lines(c,8,21,16,21);lines(c,12,17,12,21);break;
                case "terminal":c.drawRoundRect(2,4,22,20,3,3,p);lines(c,6,9,9,12,6,15);lines(c,13,15,17,15);break;
                case "relay":for(int y=4;y<=13;y+=9){c.drawRoundRect(2,y,22,y+7,2,2,p);c.drawPoint(6,y+3.5f,p);}break;
                case "folder":Path f=new Path();f.moveTo(3,8);f.lineTo(3,5);f.lineTo(10,5);f.lineTo(13,8);f.lineTo(21,8);f.lineTo(21,19);f.lineTo(3,19);f.close();c.drawPath(f,p);lines(c,3,8,13,8);break;
                case "doc":lines(c,5,2,14,2,20,8,20,22,5,22,5,2);lines(c,14,2,14,8,20,8);lines(c,9,13,16,13);lines(c,9,17,14,17);break;
                case "lock":c.drawRoundRect(4,10,20,21,3,3,p);c.drawArc(7,2,17,13,180,180,false,p);lines(c,7,7,7,10);lines(c,17,7,17,10);lines(c,12,14,12,17);break;
                case "shield":Path q=new Path();q.moveTo(12,2);q.lineTo(21,6);q.quadTo(21,18,12,22);q.quadTo(3,18,3,6);q.close();c.drawPath(q,p);lines(c,8,12,11,15,16,10);break;
                case "web":c.drawCircle(12,12,9,p);c.drawOval(8,3,16,21,p);lines(c,3,12,21,12);break;
                case "key":c.drawCircle(8,12,5,p);lines(c,13,12,22,12,22,16);lines(c,18,12,18,15);break;
                case "bell":c.drawArc(5,4,19,18,180,180,false,p);lines(c,5,11,5,14,3,17,21,17,19,14,19,11);c.drawArc(10,17,14,21,0,180,false,p);break;
                case "grid":for(int i=4;i<=14;i+=10)for(int j=4;j<=14;j+=10)c.drawRoundRect(i,j,i+6,j+6,1.2f,1.2f,p);break;
                case "signal":c.drawCircle(12,12,3,p);for(int a=-45;a<=135;a+=180){c.drawArc(5,5,19,19,a,90,false,p);c.drawArc(1,1,23,23,a,90,false,p);}break;
                case "link":lines(c,7,17,19,5);lines(c,9,5,19,5,19,15);break;
                default:c.drawCircle(12,12,8,p);
            }
        }
    }
}
