package app.ssmcp.relay;

import android.os.SystemClock;
import org.json.*;
import java.io.IOException;
import java.net.*;

/** Per-activity read model. The memory lock is never held across network or Keystore work. */
final class BrowseStore {
    private final BrowseCache<Snapshot> memory=new BrowseCache<>(24,4*1024*1024);
    private Mcp session;
    private String owner,token;
    private long opened;
    static long now(){return SystemClock.elapsedRealtime();}

    static final class Page {
        final Relay relay;
        final String key,owner,epoch,screen,at;
        final int slot;
        final long ttl,limit;
        Page(Relay relay,int tab,String mode,String at){
            this.relay=relay;
            epoch=relay.cacheEpoch();
            owner=relay.id+"|"+epoch;
            screen=mode;this.at=at;
            slot="tools".equals(mode)?1:"home".equals(mode)?tab:-1;
            key=owner+"|"+(slot>=0?"home"+slot:mode+"|"+at);
            boolean preview=FhsLayout.fileMode(mode)||"resource".equals(mode);
            ttl=preview?10000:slot==1?120000:30000;
            limit=preview?ttl:slot<0?60000:300000;
        }
        boolean persistent(){return slot==0||slot==1;}
        boolean current(){return relay.active()&&epoch.equals(relay.cacheEpoch());}
    }
    static final class Snapshot {
        final JSONObject profile;
        JSONObject info;
        JSONArray items,tools;
        String preview,wire;
        boolean single,shell,fhs,layoutChecked;
        Snapshot(JSONObject grant) throws JSONException {
            // Only presentation hints are cacheable. Keep credentials in Relay.
            profile=new JSONObject().put("issuer",grant.optString("issuer"))
                    .put("kind",grant.optString("kind")).put("managed",Relay.managed(grant));
        }
        Snapshot(String raw) throws JSONException {
            JSONObject j=new JSONObject(raw);
            profile=j.getJSONObject("profile");info=j.getJSONObject("info");
            tools=j.optJSONArray("tools");items=j.getJSONArray("items");
            single=j.optBoolean("single");shell=j.optBoolean("shell");fhs=j.optBoolean("fhs");layoutChecked=j.optBoolean("layoutChecked");wire=raw;
        }
        void finish() throws JSONException {
            wire=new JSONObject().put("profile",profile).put("info",info).put("items",items)
                    .put("tools",tools).put("single",single).put("shell",shell).put("fhs",fhs).put("layoutChecked",layoutChecked).put("preview",preview).toString();
        }
    }
    Snapshot peek(Page p){return p.current()?memory.get(p.key,now()):null;}
    boolean fresh(Page p){return p.current()&&memory.fresh(p.key,now());}
    private void remember(Page p,Snapshot s,long age){
        memory.put(p.key,s,s.wire.length()*3+512,now()-age,p.ttl,p.limit);
    }
    synchronized Snapshot restore(Page p){
        Snapshot hit=peek(p);
        if(hit!=null||!p.persistent())return hit;
        String sealedPage=p.relay.loadPage(p.epoch,p.slot);
        if(sealedPage==null)return null;
        try {
            int split=sealedPage.indexOf('\n');
            long age=System.currentTimeMillis()-Long.parseLong(sealedPage.substring(0,split));
            if(age>=0&&age<p.limit){
                Snapshot s=new Snapshot(sealedPage.substring(split+1));
                if(p.slot==1 && s.tools==null)throw new JSONException("Missing tools");
                if(p.slot==0 && !s.layoutChecked)throw new JSONException("Missing layout discovery");
                remember(p,s,age);
                return s;
            }
        }catch(RuntimeException|JSONException invalid){/* discard unreadable cache */}
        p.relay.savePage(p.epoch,p.slot,null);
        return null;
    }
    // Serializing transport access also joins overlapping reads of the same page.
    synchronized Snapshot read(Page p,boolean force) throws Exception {
        if(!p.current())throw new Mcp.Unauthorized();
        Snapshot last=peek(p);
        if(!force && last!=null && fresh(p))return last;
        try {
            JSONObject grant=p.relay.grant();
            Snapshot s=new Snapshot(grant);
            if(p.slot==2)return s;
            String bearer=grant.getString("access_token");
            // Lists and previews are fetched from the relay even on a warm connection.
            // Only refreshing the catalog needs to rediscover server capabilities.
            if((force && (p.slot==1||p.slot==0||FhsLayout.projected(p.screen))) || !p.owner.equals(owner) || !bearer.equals(token) || now()-opened>90000)close();
            if(session==null){
                owner=p.owner;token=bearer;opened=now();
                session=new Mcp(p.relay.endpoint,bearer,grant.optString(AccountIdentity.FIELD,""));
            }
            JSONObject server=session.initialize();
            s.info=new JSONObject().put("serverInfo",server.optJSONObject("serverInfo"))
                    .put("protocolVersion",server.optString("protocolVersion"))
                    .put("capabilities",server.getJSONObject("capabilities"));
            switch(p.screen){
                case "file":s.preview=session.read(p.at);break;
                case "fhs-file":s.layoutChecked=s.fhs=true;s.preview=session.readFhs(p.at);break;
                case "fhs-list":s.layoutChecked=s.fhs=true;s.items=session.listFhs(p.at);break;
                case "resource":s.preview=session.resource(p.at);break;
                case "list":s.items=session.list(p.at);break;
                default:
                    if(p.slot==1){
                        s.tools=session.tools();s.items=session.resources();
                        for(int i=0;i<s.tools.length();i++)
                            if("shell".equals(s.tools.getJSONObject(i).optString("name")))s.shell=true;
                    }else{
                        s.fhs=session.layout();s.layoutChecked=true;
                        if(s.fhs)s.items=session.listFhs("/");
                        else if(session.isRelayFilesystem())s.items=session.list("/_hosts");
                        else{s.items=session.list("/");s.single=true;}
                    }
            }
            s.finish();
            if(!p.current())throw new Mcp.Unauthorized();
            remember(p,s,0);
            if(p.slot==0 && !s.single && !s.fhs)memory.remove(p.owner+"|list|/_hosts");
            if("list".equals(p.screen) && "/_hosts".equals(p.at)){
                memory.remove(p.owner+"|home0");
                p.relay.savePage(p.epoch,0,null);
            }
            if(p.persistent() && (last==null||!last.wire.equals(s.wire)))
                p.relay.savePage(p.epoch,p.slot,System.currentTimeMillis()+"\n"+s.wire);
            return s;
        }catch(Exception e){
            if(!transientFailure(e)){
                memory.clear();
                p.relay.clearPages(p.epoch);
            }
            close();
            throw e;
        }
    }
    static boolean transientFailure(Exception e){
        return e instanceof UnknownHostException || e instanceof SocketException ||
                e instanceof SocketTimeoutException || e instanceof Mcp.Unavailable;
    }
    synchronized void invalidate(Relay r,String epoch){
        memory.clear();r.clearPages(epoch);close();
    }
    synchronized void close(){
        if(session!=null)session.close();
        owner=null;token=null;session=null;
    }
}
