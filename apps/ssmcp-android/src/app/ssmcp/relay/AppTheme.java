package app.ssmcp.relay;

import android.content.*;
import android.content.res.Configuration;
import android.content.res.Resources;
import android.os.Build;

/** Brightness and color are independent. Store the source, never a wallpaper snapshot. */
final class AppTheme {
    enum Palette {
        SYSTEM("动态取色","Dynamic color",0,0),
        BLUE("经典蓝","Blue",0xff1952cd,0xffa3bfff),
        PINE("松绿","Pine",0xff006650,0xff74dfbd),
        IRIS("鸢尾紫","Iris",0xff6840b4,0xffceafff),
        CLAY("赤陶","Clay",0xff9c402b,0xffffb39f),
        GRAPHITE("石墨","Graphite",0xff35393f,0xffdadce2);

        final String zh,en;
        final int light,night;
        Palette(String zh,String en,int light,int night){
            this.zh=zh;this.en=en;this.light=light;this.night=night;
        }
        String label(Surface host){return host.lang(zh,en);}
    }

    final boolean dark;
    final Palette palette;
    final int mode,bg,panel,ink,sub,accent,tint,soft,hair,good,red;

    static String modeName(Surface host,int mode){
        return mode==1?host.lang("浅色","Light"):mode==2?host.lang("深色","Dark"):host.lang("跟随系统","System");
    }
    String description(Surface host){return palette.label(host)+" · "+modeName(host,mode);}

    static AppTheme current(Context context){
        SharedPreferences prefs=context.getSharedPreferences("appearance",0);
        Palette selected;
        try{selected=Palette.valueOf(prefs.getString("palette","SYSTEM"));}
        catch(IllegalArgumentException bad){selected=Palette.BLUE;}
        return resolve(context,prefs.getInt("theme",0),selected);
    }

    static AppTheme resolve(Context context,int mode,Palette choice){
        boolean night=(context.getResources().getConfiguration().uiMode&Configuration.UI_MODE_NIGHT_MASK)
                ==Configuration.UI_MODE_NIGHT_YES;
        if(mode<0||mode>2)mode=0;
        boolean dark=mode==0?night:mode==2;
        if(choice==Palette.SYSTEM){
            if(Build.VERSION.SDK_INT>=31){
                try{
                    int color=context.getColor(dark?android.R.color.system_accent1_200:android.R.color.system_accent1_600);
                    int neutral=context.getColor(dark?android.R.color.system_neutral1_900:android.R.color.system_neutral1_10);
                    if((color>>>24)==255 && (neutral>>>24)==255)
                        return new AppTheme(mode,choice,dark,color,neutral);
                }catch(Resources.NotFoundException unavailable){ /* Use the built-in palette. */ }
            }
            choice=Palette.BLUE;
        }
        return fixed(mode,choice,dark);
    }

    static AppTheme fixed(int mode,Palette choice,boolean dark){
        int accent=dark?choice.night:choice.light;
        return new AppTheme(mode,choice,dark,accent,mix(dark?0xff101114:0xfffafafa,accent,2));
    }

    private AppTheme(int mode,Palette palette,boolean dark,int accent,int neutral){
        this.mode=mode;this.palette=palette;this.dark=dark;this.accent=accent;
        bg=dark?mix(neutral,0xff000000,34):neutral;
        panel=dark?mix(bg,0xffffffff,4):0xffffffff;
        ink=dark?0xfff5f5f6:0xff14171b;
        sub=mix(panel,ink,dark?72:69);
        tint=mix(panel,accent,dark?19:10);
        soft=mix(panel,ink,dark?6:5);
        hair=mix(panel,ink,dark?12:11);
        good=dark?0xff5bd8ae:0xff006f56;
        red=dark?0xffff9c95:0xffab302c;
    }

    static int mix(int from,int to,int percent){
        int value=0xff000000;
        for(int shift=0;shift<=16;shift+=8){
            int a=(from>>shift)&255,b=(to>>shift)&255;
            value|=((a*(100-percent)+b*percent+50)/100)<<shift;
        }
        return value;
    }
}
