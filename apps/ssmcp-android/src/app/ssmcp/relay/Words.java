package app.ssmcp.relay;

import android.content.Context;
import java.util.Locale;

final class Words {
    static boolean english(Context c){
        int choice=c.getSharedPreferences("appearance",0).getInt("language",0);
        return choice==2 || (choice==0 && !"zh".equals(Locale.getDefault().getLanguage()));
    }
    static String get(Context c,String cn,String en){return english(c)?en:cn;}
}
