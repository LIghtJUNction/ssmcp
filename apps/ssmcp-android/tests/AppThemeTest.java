package app.ssmcp.relay;

/** Contrast of normal-sized text, including both types of action in the approval card. */
public final class AppThemeTest {
    private static double linear(int channel){
        double s=(channel&255)/255.0;
        return s<=.04045?s/12.92:Math.pow((s+.055)/1.055,2.4);
    }
    private static double luminance(int color){
        return .2126*linear(color>>16)+.7152*linear(color>>8)+.0722*linear(color);
    }
    private static void check(int a,int b){
        double x=luminance(a)+.05,y=luminance(b)+.05;
        if(Math.max(x,y)/Math.min(x,y)<4.5)throw new AssertionError(Integer.toHexString(a)+" / "+Integer.toHexString(b));
    }
    public static void main(String[] args){
        for(AppTheme.Palette p:AppTheme.Palette.values()){
            if(p==AppTheme.Palette.SYSTEM)continue;
            for(boolean night:new boolean[]{false,true}){
                AppTheme c=AppTheme.fixed(night?2:1,p,night);
                for(int bg:new int[]{c.panel,c.bg,c.soft}){
                    check(c.ink,bg);check(c.sub,bg);check(c.accent,bg);
                }
                check(c.accent,c.tint);
                check(c.accent,night?c.bg:0xffffffff);
            }
        }
        System.out.println("PASS built-in palettes in light and dark modes");
    }
}
