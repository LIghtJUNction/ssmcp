package app.ssmcp.relay;

import android.app.Activity;
import android.os.Bundle;
import android.content.SharedPreferences;
import android.util.Log;
import org.json.JSONObject;
import java.lang.reflect.Method;
import java.io.IOException;

/** Disposable Android fixture: exercises real SharedPreferences + AndroidKeyStore, not production accounts. */
public final class AccountStorageFixture extends Activity {
    private static final String TAG="SSMCPAccountFixture";
    private static final String ENDPOINT="http://127.0.0.1:18777/mcp";
    interface Check{void run() throws Exception;}
    private static void require(boolean ok){if(!ok)throw new AssertionError("Account isolation failed");}
    private static void denied(Check check) throws Exception{
        try{check.run();throw new AssertionError("Unexpected account accepted");}catch(IOException expected){}
    }
    private static JSONObject grant(String token) throws Exception{return new JSONObject().put("access_token",token);}
    @Override public void onCreate(Bundle state){
        super.onCreate(state);
        final String run=getIntent().getStringExtra("run");
        new Thread(()->{
            try{test();Log.i(TAG,"PASS "+run);}catch(Throwable e){Log.e(TAG,"FAIL "+run,e);}
            runOnUiThread(this::finish);
        }).start();
    }
    private void loginOptions() throws Exception{
        java.net.URI origin=java.net.URI.create("https://relay.example");
        JSONObject doc=new JSONObject().put("resource",origin+"/tunnel/alice")
                .put("authorization_servers",new org.json.JSONArray().put(origin.toString()))
                .put("scopes_supported",new org.json.JSONArray().put("publish"))
                .put("ssmcp_connection_name",new JSONObject().put("status","registered"));
        JSONObject meta=new JSONObject().put("issuer",origin.toString())
                .put("authorization_endpoint",origin+"/oauth/authorize")
                .put("token_endpoint",origin+"/oauth/token").put("registration_endpoint",origin+"/oauth/register")
                .put("device_authorization_endpoint",origin+"/oauth/device/code").put("ssmcp_mobile_device_approval",true)
                .put("grant_types_supported",new org.json.JSONArray().put("authorization_code").put("urn:ietf:params:oauth:grant-type:device_code"));
        PublisherLoginOptions all=PublisherLoginOptions.fromDocuments(origin,"alice",doc,meta);
        require(all.deviceCode&&all.mobile&&all.oauth);
        doc.getJSONObject("ssmcp_connection_name").put("status","available");
        require(!PublisherLoginOptions.fromDocuments(origin,"alice",doc,meta).mobile);
        meta.remove("device_authorization_endpoint");
        PublisherLoginOptions oauth=PublisherLoginOptions.fromDocuments(origin,"alice",doc,meta);
        require(!oauth.deviceCode&&!oauth.mobile&&oauth.oauth);
        doc.put("scopes_supported",new org.json.JSONArray().put("mcp"));
        denied(()->PublisherLoginOptions.fromDocuments(origin,"alice",doc,meta));
        doc.put("scopes_supported",new org.json.JSONArray().put("publish"));
        meta.put("token_endpoint","https://other.example/token");
        denied(()->PublisherLoginOptions.fromDocuments(origin,"alice",doc,meta));
    }
    private void test() throws Exception{
        loginOptions();
        require(Relay.all(this).isEmpty());
        Relay a=Relay.draft(this,ENDPOINT,"",null,false);
        // Exactly the pre-identity encrypted format; fixture-only reflection, never a production path.
        Method save=Relay.class.getDeclaredMethod("saveGrant",JSONObject.class,boolean.class);
        save.setAccessible(true);save.invoke(a,grant("demo"),true);
        require(a.grant().optString(AccountIdentity.FIELD,"").isEmpty());
        String oldEpoch=a.cacheEpoch();a.savePage(oldEpoch,0,"legacy A");
        require("legacy A".equals(a.loadPage(oldEpoch,0)));
        Relay pre=Relay.draft(this,ENDPOINT,"Second",null,true);
        denied(()->pre.store(grant("demo2"),false,true));
        require(Relay.all(this).size()==1);
        Relay same=Relay.draft(this,ENDPOINT,"",a,false);
        require(a.id.equals(same.id));same.store(grant("demo"),true,false);
        require(!oldEpoch.equals(a.cacheEpoch()) && a.loadPage(oldEpoch,0)==null);
        Relay b=Relay.draft(this,ENDPOINT,"Second",null,true);
        b.store(grant("demo2"),false,true);
        require(!a.id.equals(b.id) && Relay.all(this).size()==2);
        String ea=a.cacheEpoch(),eb=b.cacheEpoch();
        a.savePage(ea,0,"A");b.savePage(eb,0,"B");
        require("A".equals(a.loadPage(ea,0))&&"B".equals(b.loadPage(eb,0)));
        require("demo".equals(a.grant().getString("access_token")));
        require("demo2".equals(b.grant().getString("access_token")));
        denied(()->Relay.draft(this,ENDPOINT,"",null,false));
        Relay duplicate=Relay.draft(this,ENDPOINT,"Duplicate",null,true);
        denied(()->duplicate.store(grant("demo"),false,true));
        denied(()->a.store(grant("demo2"),true,false));
        require("A".equals(a.loadPage(ea,0))&&"B".equals(b.loadPage(eb,0)));
        require(Relay.all(this).size()==2 && a.cacheEpoch().equals(ea) && b.cacheEpoch().equals(eb));
        SharedPreferences p=getSharedPreferences("relays",0);
        String sealedA=p.getString("grant."+a.id,""),sealedB=p.getString("grant."+b.id,"");
        require(!sealedA.isEmpty()&&!sealedB.isEmpty()&&!sealedA.equals(sealedB));
        p.edit().putString("grant."+b.id,sealedA).commit();
        denied(b::grant);p.edit().putString("grant."+b.id,sealedB).commit();
        a.select();require(a.id.equals(p.getString("current","")));
        b.select();require(b.id.equals(p.getString("current","")));
        b.remove();require(Relay.find(this,b.id)==null && Relay.all(this).size()==1);
        denied(()->b.store(grant("demo2"),true,false));
        require(a.active() && "demo".equals(a.grant().getString("access_token")) && "A".equals(a.loadPage(ea,0)));
        require(!p.contains("grant."+b.id) && !p.contains("page."+b.id+".0") && !p.contains("current"));
    }
}
