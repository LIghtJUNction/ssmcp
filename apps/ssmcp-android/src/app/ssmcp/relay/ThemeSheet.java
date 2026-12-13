package app.ssmcp.relay;

import android.app.Dialog;
import android.graphics.*;
import android.os.Build;
import android.view.*;
import android.widget.*;
import app.ssmcp.relay.AppTheme.Palette;

/** Preview changes on the sheet. Closing it without Apply leaves the app untouched. */
final class ThemeSheet {
    private final Surface a;
    private final LinearLayout page;
    private final Dialog dialog;
    private final AppTheme original;
    private AppTheme colors;

    ThemeSheet(Surface host){
        a=host;
        original=colors=AppTheme.current(a);
        page=a.line(true);
        dialog=a.sheet(page);
        render();
    }

    private void apply(){
        dialog.dismiss();
        if(original.mode==colors.mode && original.palette==colors.palette)return;
        a.getSharedPreferences("appearance",0).edit().putInt("theme",colors.mode)
                .putString("palette",colors.palette.name()).apply();
        a.recreate();
    }

    private void preview(int mode,Palette palette){
        if(colors.mode==mode && colors.palette==palette)return;
        colors=AppTheme.resolve(a,mode,palette);
        render();
    }

    private void render(){
        AppTheme c=colors;
        page.removeAllViews();
        ((View)page.getParent()).setBackground(a.box(c.panel,28));
        LinearLayout header=a.add(page,a.line(false));
        TextView title=a.put(header,a.type(a.lang("主题","Theme"),25,c.ink,true),0,a.wrap,1);
        title.setAccessibilityHeading(true);
        TextView apply=a.put(header,a.type(a.lang("应用","Apply"),15,c.dark?c.bg:Color.WHITE,true),a.wrap,a.wrap,0);
        a.pad(apply,21,10);apply.setMinHeight(a.dp(48));apply.setGravity(Gravity.CENTER);
        a.hit(apply,c.accent,24,this::apply);
        a.space(page,22);
        LinearLayout modes=a.add(page,a.line(false));
        modes.setBackground(a.box(c.soft,26));a.pad(modes,4,4);
        for(int i=0;i<3;i++){
            int mode=i;
            boolean selected=i==c.mode;
            TextView button=a.put(modes,a.type(AppTheme.modeName(a,i),14,selected?c.accent:c.sub,true),0,a.wrap,1);
            button.setMinHeight(a.dp(48));button.setGravity(Gravity.CENTER);button.setSelected(selected);
            a.hit(button,selected?c.panel:0,24,()->preview(mode,c.palette));
        }

        AppTheme dynamic=AppTheme.resolve(a,c.mode,Palette.SYSTEM);
        if(dynamic.palette==Palette.SYSTEM){
            a.space(page,18);
            boolean selected=c.palette==Palette.SYSTEM;
            LinearLayout row=a.add(page,a.line(false));
            row.setSelected(selected);
            a.pad(row,10,12);
            a.put(row,new Swatch(dynamic),a.dp(48),a.dp(48),0);
            a.space(row,8);
            LinearLayout labels=a.put(row,a.line(true),0,a.wrap,1);
            a.text(labels,Palette.SYSTEM.label(a),16,c.ink,true);
            a.space(labels,4);
            a.text(labels,a.lang("跟随系统壁纸与配色","Use Android wallpaper colors"),13,c.sub,false);
            if(selected)a.put(row,a.new Symbol("yes",c.accent),a.dp(28),a.dp(28),0);
            a.hit(row,selected?c.tint:c.soft,20,()->preview(c.mode,Palette.SYSTEM));
        }

        a.space(page,22);
        LinearLayout label=a.add(page,a.line(false));
        a.put(label,a.type(a.lang("固定配色","Preset colors"),14,c.sub,true),0,a.wrap,1);
        if(c.palette!=Palette.SYSTEM)
            a.put(label,a.type(c.palette.label(a),14,c.accent,true),a.wrap,a.wrap,0);
        a.space(page,10);
        LinearLayout chips=a.add(page,a.line(false));
        for(Palette p:Palette.values()){
            if(p==Palette.SYSTEM)continue;
            Swatch chip=a.put(chips,new Swatch(AppTheme.resolve(a,c.mode,p)),0,a.dp(54),1);
            chip.setSelected(p==c.palette);
            chip.setContentDescription(p.label(a));
            a.hit(chip,0,28,()->preview(c.mode,p));
        }
    }

    private final class Swatch extends View {
        private final Paint paint=new Paint(Paint.ANTI_ALIAS_FLAG);
        private final AppTheme sample;
        Swatch(AppTheme sample){super(a);this.sample=sample;}
        @Override public CharSequence getAccessibilityClassName(){return android.widget.RadioButton.class.getName();}
        @Override protected void onDraw(Canvas canvas){
            float x=getWidth()/2f,y=getHeight()/2f;
            float r=Math.min(a.dp(18),Math.min(x,y)-a.dp(5));
            paint.setStyle(Paint.Style.FILL);paint.setColor(sample.accent);
            canvas.drawCircle(x,y,r,paint);
            if(sample.palette==Palette.SYSTEM && Build.VERSION.SDK_INT>=31){
                paint.setColor(a.getColor(sample.dark?android.R.color.system_accent2_300:android.R.color.system_accent2_400));
                canvas.drawArc(x-r,y-r,x+r,y+r,0,180,true,paint);
                paint.setColor(a.getColor(sample.dark?android.R.color.system_accent3_200:android.R.color.system_accent3_300));
                canvas.drawArc(x-r,y-r,x+r,y+r,0,90,true,paint);
            }else if(isSelected()){
                paint.setStyle(Paint.Style.STROKE);paint.setStrokeWidth(a.dp(2));
                canvas.drawCircle(x,y,r+a.dp(4),paint);
                paint.setColor(sample.dark?sample.bg:Color.WHITE);
                paint.setStrokeCap(Paint.Cap.ROUND);
                canvas.drawLine(x-.42f*r,y,x-.1f*r,y+.31f*r,paint);
                canvas.drawLine(x-.1f*r,y+.31f*r,x+.45f*r,y-.32f*r,paint);
            }
        }
    }
}
