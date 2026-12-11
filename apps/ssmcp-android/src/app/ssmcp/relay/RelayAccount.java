package app.ssmcp.relay;

import org.json.JSONException;
import org.json.JSONObject;
import java.io.*;
import java.net.HttpURLConnection;
import java.net.URI;
import java.net.URL;
import java.nio.charset.StandardCharsets;

/** A management grant is valid only for its relay, account generation and advertised route. */
final class RelayAccount {
    static final class Failure extends IOException {
        final int status;
        final String reason;
        Failure(int status, String reason) { this.status=status; this.reason=reason; }
    }

    final Relay relay;
    boolean worker,hosted;
    private final String epoch;
    private static final int LIMIT=1024*1024;

    RelayAccount(Relay relay) {
        this.relay=relay;
        epoch=relay.cacheEpoch();
    }

    boolean current() { return relay.current(epoch); }

    static JSONObject action(String name, Object... fields) {
        try {
            JSONObject body=new JSONObject().put("action",name);
            for(int i=0;i<fields.length;i+=2)body.put((String)fields[i],fields[i+1]);
            return body;
        } catch(JSONException impossible) { throw new IllegalArgumentException(impossible); }
    }

    JSONObject request(JSONObject change) throws Exception {
        if(!current())throw new Failure(401,"");
        JSONObject grant=relay.grant();
        if(!current())throw new Failure(401,"");
        if(!Relay.managed(grant))throw new Failure(403,"no_grant");
        String endpoint=grant.getString("ssmcp_management_endpoint");
        if(!endpoint.equals(relay.origin+"/oauth/mobile") &&
                !endpoint.equals(relay.origin+"/ssmcp/oauth/mobile") &&
                !endpoint.equals(relay.origin+"/client-oauth/mobile"))throw new Failure(403,"endpoint");
        worker=endpoint.equals(relay.origin+"/client-oauth/mobile");
        hosted=endpoint.equals(relay.origin+"/ssmcp/oauth/mobile");
        HttpURLConnection h=(HttpURLConnection)new URL(endpoint+"?view=account").openConnection();
        try {
            h.setUseCaches(false);
            h.setInstanceFollowRedirects(false);
            h.setConnectTimeout(8000);
            h.setReadTimeout(15000);
            h.setRequestProperty("Accept","application/json");
            h.setRequestProperty("Authorization","Bearer "+grant.getString("management_token"));
            if(change!=null) {
                byte[] bytes=change.toString().getBytes(StandardCharsets.UTF_8);
                h.setRequestMethod("POST");
                h.setRequestProperty("Content-Type","application/json");
                h.setDoOutput(true);
                h.setFixedLengthStreamingMode(bytes.length);
                if(!current())throw new Failure(401,"");
                try(OutputStream out=h.getOutputStream()) { out.write(bytes); }
            }
            int code=h.getResponseCode();
            boolean success=code>=200 && code<300;
            JSONObject result=null;
            try(InputStream in=success?h.getInputStream():h.getErrorStream()) {
                if(in!=null){
                    ByteArrayOutputStream buffer=new ByteArrayOutputStream();
                    byte[] bytes=new byte[8192];
                    for(int n;(n=in.read(bytes))!=-1;) {
                        if(n+buffer.size()>LIMIT)throw new Failure(413,"");
                        buffer.write(bytes,0,n);
                    }
                    try { result=new JSONObject(buffer.toString("UTF-8")); }
                    catch(JSONException ignored) { /* A proxy may have returned an HTML error. */ }
                }
            }
            if(!success || result==null || result.has("error") ||
                    (change!=null && !result.optBoolean("ok")))
                throw new Failure(code,result==null?"":result.optString("error"));
            if(!current())throw new Failure(401,"");
            return result;
        } finally { h.disconnect(); }
    }

    // Keep payment handoff separate from the authenticated transport. Never forward a grant.
    URI checkout(String address) {
        if(address.startsWith("/") && !address.startsWith("//"))address=relay.origin+address;
        try {
            URI uri=URI.create(address);
            if(address.length()<=4096 && "https".equals(uri.getScheme()) && uri.getHost()!=null &&
                    uri.getRawUserInfo()==null && (uri.getPort()==-1 || uri.getPort()==443) &&
                    uri.getHost().matches("[a-zA-Z0-9.-]+"))return uri;
        } catch(IllegalArgumentException ignored) {}
        return null;
    }
}
