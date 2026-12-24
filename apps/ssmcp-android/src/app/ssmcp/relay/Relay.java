package app.ssmcp.relay;

import android.content.*;
import android.content.pm.ApplicationInfo;
import android.security.keystore.*;
import android.util.Base64;
import org.json.*;
import java.io.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.util.*;
import java.util.concurrent.ConcurrentHashMap;
import javax.crypto.*;
import javax.crypto.spec.GCMParameterSpec;

/** One independently encrypted grant per local account UUID. Nothing is published from the phone. */
final class Relay {
    final String id, endpoint, origin, label;
    private final SharedPreferences prefs;
    private final Context app;
    private static final String KEY = "relay.v1";
    private static final int PAGE_LIMIT = 192 * 1024;
    private static final Object accountLock=new Object();
    private static final Map<String,Object> locks = new ConcurrentHashMap<>();

    static String normalize(Context c, String input) throws IOException {
        String value = input.trim();
        if (!value.contains("://")) value = "https://" + value;
        try {
            URI u = new URI(value);
            boolean fixture = (c.getApplicationInfo().flags & ApplicationInfo.FLAG_DEBUGGABLE) != 0
                    && "http".equals(u.getScheme()) && "127.0.0.1".equals(u.getHost());
            if ((!fixture && !"https".equalsIgnoreCase(u.getScheme())) || u.getHost()==null
                    || u.getUserInfo()!=null || u.getRawQuery()!=null || u.getRawFragment()!=null
                    || u.getPort()==0 || u.getPort()>65535 || value.length()>1024)
                throw new URISyntaxException("", "");
            String path = u.getRawPath().replaceAll("/+$","");
            if (path.isEmpty()) path="/mcp";
            if (!path.matches("/mcp(?:/[A-Za-z0-9._~-]+)*") || !u.normalize().equals(u))
                throw new URISyntaxException("", "");
            return (fixture?"http":"https")+"://"+u.getRawAuthority().toLowerCase(Locale.ROOT)+path;
        } catch (URISyntaxException e) { throw new IOException("请填写 HTTPS 域名或完整的 /mcp 地址"); }
    }

    private Relay(Context c,String id,String endpoint,String alias) {
        this.id=id;
        app=c.getApplicationContext();
        prefs=c.getSharedPreferences("relays",0);
        this.endpoint=endpoint;
        URI u=URI.create(endpoint);
        origin=u.getScheme()+"://"+u.getRawAuthority();
        this.label=alias.isEmpty()?u.getRawAuthority():alias;
    }
    static Relay draft(Context c,String url,String alias,Relay existing,boolean another) throws Exception {
        String ep=normalize(c,url);
        if(existing!=null){
            if(!existing.active() || !existing.endpoint.equals(ep))throw new IOException("This account address cannot change");
            return existing;
        }
        if(!another)for(Relay r:all(c))if(r.endpoint.equals(ep))
            throw new IOException("This relay is already added. Switch accounts or choose Add another account.");
        if(another && (alias.trim().isEmpty() || alias.trim().length()>42))
            throw new IOException("Enter a local account name (1–42 characters)");
        return new Relay(c,UUID.randomUUID().toString(),ep,alias.trim());
    }
    static List<Relay> all(Context c) {
        SharedPreferences p=c.getSharedPreferences("relays",0);
        List<Relay> result=new ArrayList<>();
        for(String k:p.getAll().keySet()) if(k.startsWith("url.")) {
            String id=k.substring(4);
            result.add(new Relay(c,id,p.getString(k,""),p.getString("alias."+id,"")));
        }
        Collections.sort(result, Comparator.comparing(r -> r.label));
        return result;
    }
    static Relay find(Context c,String id) {
        for(Relay r: all(c)) if(r.id.equals(id)) return r;
        return null;
    }
    void select(){ prefs.edit().putString("current",id).apply(); }
    void rename(String name){ prefs.edit().putString("alias."+id,name.trim()).apply(); }
    private Object lock(){ return locks.computeIfAbsent(id,k -> new Object()); }
    void remove(){
        synchronized(lock()){
            SharedPreferences.Editor edit=withoutPages(prefs.edit()).remove("epoch."+id).remove("url."+id)
                    .remove("alias."+id).remove("grant."+id);
            if(id.equals(prefs.getString("current","")))edit.remove("current");
            edit.apply();
        }
    }
    boolean active(){return endpoint.equals(prefs.getString("url."+id,null));}
    private static synchronized SecretKey key() throws Exception {
        KeyStore store=KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        if(store.containsAlias(KEY)) return (SecretKey)store.getKey(KEY,null);
        KeyGenerator gen=KeyGenerator.getInstance("AES","AndroidKeyStore");
        gen.init(new KeyGenParameterSpec.Builder(KEY,KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setKeySize(256).setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build());
        return gen.generateKey();
    }
    private byte[] aad(){return (id+"\n"+endpoint).getBytes(StandardCharsets.UTF_8);}
    private static String seal(byte[] bytes,byte[] binding) throws Exception {
        Cipher aes=Cipher.getInstance("AES/GCM/NoPadding");
        aes.init(Cipher.ENCRYPT_MODE,key());
        aes.updateAAD(binding);
        return Base64.encodeToString(aes.getIV(),Base64.NO_WRAP)+"."+
                Base64.encodeToString(aes.doFinal(bytes),Base64.NO_WRAP);
    }
    private static String unseal(String sealed,byte[] binding) throws Exception {
        String[] parts=sealed.split("\\.",2);
        Cipher aes=Cipher.getInstance("AES/GCM/NoPadding");
        aes.init(Cipher.DECRYPT_MODE,key(),new GCMParameterSpec(128,Base64.decode(parts[0],Base64.NO_WRAP)));
        aes.updateAAD(binding);
        return new String(aes.doFinal(Base64.decode(parts[1],Base64.NO_WRAP)),StandardCharsets.UTF_8);
    }
    String cacheEpoch(){return prefs.getString("epoch."+id,"legacy");}
    private String pageKey(int slot){return "page."+id+"."+slot;}
    private byte[] pageBinding(String epoch,int slot){
        return (id+"\n"+endpoint+"\npage.v1\n"+epoch+"\n"+slot).getBytes(StandardCharsets.UTF_8);
    }
    private SharedPreferences.Editor withoutPages(SharedPreferences.Editor edit){
        return edit.remove(pageKey(0)).remove(pageKey(1));
    }
    boolean current(String epoch){return active() && cacheEpoch().equals(epoch);}
    String loadPage(String epoch,int slot){
        synchronized(lock()){
            if((slot!=0 && slot!=1) || !current(epoch)) return null;
            try {
                String sealed=prefs.getString(pageKey(slot),null);
                return sealed==null ? null : unseal(sealed,pageBinding(epoch,slot));
            } catch(Exception invalid){
                prefs.edit().remove(pageKey(slot)).apply();
                return null;
            }
        }
    }
    void savePage(String epoch,int slot,String data){
        synchronized(lock()){
            if((slot!=0 && slot!=1) || !current(epoch)) return;
            String sealed=null;
            if(data!=null && data.length()<=PAGE_LIMIT){
                byte[] bytes=data.getBytes(StandardCharsets.UTF_8);
                if(bytes.length<=PAGE_LIMIT){
                    try {sealed=seal(bytes,pageBinding(epoch,slot));}
                    catch(Exception ignored){} // A failed replacement invalidates only this page.
                }
            }
            if(sealed==null) prefs.edit().remove(pageKey(slot)).apply();
            else prefs.edit().putString(pageKey(slot),sealed).apply();
        }
    }
    void clearPages(String epoch){
        synchronized(lock()){
            if(current(epoch)) withoutPages(prefs.edit()).commit();
        }
    }
    void store(JSONObject grant,boolean existing,boolean explicitAdd) throws Exception {
        synchronized(accountLock){
            synchronized(lock()){
                String previous=active()?open().optString(AccountIdentity.FIELD,""): "";
                List<String> siblings=new ArrayList<>();
                for(Relay r:all(app))if(!id.equals(r.id)&&endpoint.equals(r.endpoint))siblings.add(r.identity());
                AccountIdentity.checkTarget(existing,active(),explicitAdd,siblings);
                String candidate=AccountIdentity.verify(endpoint,grant.getString("access_token"),
                        explicitAdd || !previous.isEmpty() || !siblings.isEmpty());
                AccountIdentity.check(previous,candidate,siblings,explicitAdd);
                grant.remove(AccountIdentity.FIELD);
                if(!candidate.isEmpty())grant.put(AccountIdentity.FIELD,candidate);
                saveGrant(grant,true);
                Watch.clear(app,this);
            }
        }
    }
    private String identity(){
        try{return open().optString(AccountIdentity.FIELD,"");}
        catch(IOException invalid){return "";}
    }
    // Both callers hold the relay lock. Token rotation keeps the current user's pages.
    private void saveGrant(JSONObject grant,boolean login) throws Exception {
        String sealed=seal(grant.toString().getBytes(StandardCharsets.UTF_8),aad());
        SharedPreferences.Editor edit=prefs.edit().putString("grant."+id,sealed)
                .putString("url."+id,endpoint).putString("alias."+id,prefs.getString("alias."+id,label));
        if(login) withoutPages(edit).putString("epoch."+id,UUID.randomUUID().toString());
        if(!edit.commit()) throw new IOException("无法保存登录，请检查手机空间");
    }
    private JSONObject open() throws IOException {
        try {
            return new JSONObject(unseal(prefs.getString("grant."+id,""),aad()));
        } catch(Exception e){throw new IOException("本机登录已失效，请重新登录");}
    }
    JSONObject grant() throws Exception {
        synchronized(lock()){
            JSONObject g=open();
            if(g.optLong("expires_at",Long.MAX_VALUE)<=now()+90){
                if(g.optString("refresh_token").isEmpty()) throw new IOException("授权已到期，请重新登录");
                String expected=g.optString(AccountIdentity.FIELD,"");
                g=Login.refresh(g);
                if(!expected.isEmpty()){
                    String actual=AccountIdentity.verify(endpoint,g.getString("access_token"),true);
                    AccountIdentity.check(expected,actual,Collections.emptyList(),false);
                }
                saveGrant(g,false);
            } else {
                // A named account must also fail closed if a relay is downgraded or replaced.
                String expected=g.optString(AccountIdentity.FIELD,"");
                if(!expected.isEmpty())AccountIdentity.check(expected,
                        AccountIdentity.verify(endpoint,g.getString("access_token"),true),
                        Collections.emptyList(),false);
            }
            return g;
        }
    }
    static long now(){return System.currentTimeMillis()/1000L;}
    static boolean managed(JSONObject g){
        return !g.optString("management_token").isEmpty()&&!g.optString("ssmcp_management_endpoint").isEmpty();
    }
    String portal(JSONObject g,String item) {
        String issuer=g.optString("issuer");
        boolean hosted=issuer.equals(origin+"/ssmcp") || "hosted".equals(g.optString("kind"));
        boolean worker=issuer.endsWith("/client-oauth") || "worker".equals(g.optString("kind"));
        String prefix=hosted?"/ssmcp":"";
        if("device".equals(item)) return origin+(worker?"/oauth/verify":prefix+"/oauth/device");
        if("access".equals(item)) return origin+prefix+"/_/resource";
        return origin+(worker?"/":hosted?"/ssmcp/mounts":"/account/mounts");
    }
    JSONObject inbox() throws Exception {return management(null,cacheEpoch());}
    /** Additive, read-only owner view. Null means this relay does not implement it. */
    JSONObject notifications(String epoch) throws Exception {
        return management(null,epoch,true);
    }
    void decide(JSONObject request, boolean approve,String number,String epoch) throws Exception {
        if(request.optLong("expires_at")<=now()) throw new IOException("此请求已过期");
        JSONObject body=new JSONObject().put("id",request.getString("id")).put("decision",approve?"approve":"deny");
        if(approve && "number".equals(request.optString("mode"))) {
            int n=request.getInt("digits");
            if(n<2 || n>12 || !number.matches("[0-9]{"+n+"}")) throw new IOException("请输入 "+n+" 位数字");
            body.put("number",number);
        } else if(approve && !"tap".equals(request.optString("mode"))) throw new IOException("请在中继网页中确认");
        if(!management(body,epoch).optBoolean("ok")) throw new IOException("未收到确认，请刷新");
    }
    private JSONObject management(JSONObject body,String epoch) throws Exception {
        return management(body,epoch,false);
    }
    private JSONObject management(JSONObject body,String epoch,boolean notifications) throws Exception {
        JSONObject g;
        synchronized(lock()){
            if(!current(epoch))throw new IOException("登录已变更，请重新确认");
            g=grant();
            if(!managed(g)){
                Watch.clear(app,this);
                throw new IOException("请到中继网页完成授权");
            }
        }
        String url=g.getString("ssmcp_management_endpoint");
        if(!url.equals(origin+"/oauth/mobile") && !url.equals(origin+"/ssmcp/oauth/mobile")
                && !url.equals(origin+"/client-oauth/mobile")) throw new IOException("审批地址无效");
        if(notifications){
            if(!url.equals(origin+"/oauth/mobile"))return null;
            url+="?view=notifications";
        }
        HttpURLConnection h=(HttpURLConnection)new URL(url).openConnection();
        try {
            h.setUseCaches(false);
            h.setInstanceFollowRedirects(false);
            h.setConnectTimeout(notifications?4000:8000);
            h.setReadTimeout(notifications?5000:10000);
            h.setRequestProperty("Authorization","Bearer "+g.getString("management_token"));
            h.setRequestProperty("Accept","application/json");
            if(notifications)h.setRequestProperty("Accept-Language",Words.english(app)?"en-US":"zh-CN");
            if(body!=null) {
                byte[] bytes=body.toString().getBytes(StandardCharsets.UTF_8);
                h.setRequestMethod("POST");
                h.setRequestProperty("Content-Type","application/json");
                h.setDoOutput(true);
                h.setFixedLengthStreamingMode(bytes.length);
                try(OutputStream out=h.getOutputStream()){out.write(bytes);}
            }
            int code=h.getResponseCode();
            if(notifications && (code==404 || code==501))return null;
            switch(code) {
                case 401:case 403:
                    if(!notifications && current(epoch))Watch.clear(app,this);
                    throw new IOException("审批权限已失效，请重新登录");
                case 400:throw new IOException("请核对设备上的数字后再试");
                case 409:case 410:throw new IOException("请求已处理或过期");
                case 429:throw new IOException("尝试次数过多，请稍后再试");
            }
            if(code!=200) throw new IOException("中继没有确认操作 (HTTP "+code+")");
            try(InputStream in=h.getInputStream()){
                ByteArrayOutputStream out=new ByteArrayOutputStream();
                byte[] chunk=new byte[4096];
                int n;
                while((n=in.read(chunk))!=-1){
                    if(out.size()+n>512*1024) throw new IOException("审批列表过大");
                    out.write(chunk,0,n);
                }
                JSONObject response=new JSONObject(out.toString("UTF-8"));
                if(notifications && !response.has("notifications"))return null;
                if(!current(epoch))throw new IOException("登录已变更，请重新确认");
                return response;
            }
        } finally {h.disconnect();}
    }
    static JSONObject request(JSONArray requests,String id){
        if(requests==null) return null;
        for (int i=0;i<requests.length();i++){
            JSONObject r=requests.optJSONObject(i);
            if(r!=null && id.equals(r.optString("id")) && !id.isEmpty() && r.optLong("expires_at")>now()
                    && ("tap".equals(r.optString("mode"))||"number".equals(r.optString("mode")))) return r;
        }
        return null;
    }
}
