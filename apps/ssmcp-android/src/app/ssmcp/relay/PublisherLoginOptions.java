package app.ssmcp.relay;

import java.io.*;
import java.net.*;
import org.json.*;

/** Unauthenticated discovery only. Never sends the manager's consumer grant. */
final class PublisherLoginOptions {
    final boolean deviceCode,mobile,oauth;
    private PublisherLoginOptions(boolean deviceCode,boolean mobile,boolean oauth){
        this.deviceCode=deviceCode;this.mobile=mobile;this.oauth=oauth;
    }
    private static boolean same(URI origin,URI u){
        return "https".equals(u.getScheme()) && u.getRawUserInfo()==null &&
                u.getRawQuery()==null && u.getRawFragment()==null &&
                origin.getHost().equalsIgnoreCase(u.getHost()) &&
                port(origin)==port(u) && u.normalize().equals(u);
    }
    private static int port(URI u){return u.getPort()<0?443:u.getPort();}
    private static URI endpoint(URI origin,JSONObject j,String key) throws Exception{
        URI u=URI.create(j.getString(key));
        if(!same(origin,u))throw new IOException("Unexpected authorization endpoint");
        return u;
    }
    private static JSONObject get(URI u) throws Exception{
        HttpURLConnection h=(HttpURLConnection)u.toURL().openConnection();
        try{
            h.setInstanceFollowRedirects(false);h.setUseCaches(false);
            h.setConnectTimeout(6000);h.setReadTimeout(8000);
            h.setRequestProperty("Accept","application/json");
            if(h.getResponseCode()!=200)throw new IOException("Relay discovery unavailable");
            try(InputStream in=h.getInputStream()){
                ByteArrayOutputStream out=new ByteArrayOutputStream();
                byte[] bytes=new byte[4096];
                for(int n;(n=in.read(bytes))!=-1;){
                    if(out.size()+n>131072)throw new IOException("Relay discovery exceeds limit");
                    out.write(bytes,0,n);
                }
                return new JSONObject(out.toString("UTF-8"));
            }
        }finally{h.disconnect();}
    }
    private static boolean contains(JSONArray items,String value){
        if(items==null)return false;
        for(int i=0;i<items.length();i++)if(value.equals(items.optString(i)))return true;
        return false;
    }
    static PublisherLoginOptions discover(URI origin,String name) throws Exception{
        PublisherConfig.target(name,origin.getHost());
        if(!same(origin,origin))throw new IOException("HTTPS relay is required");
        String path="/tunnel/"+name;
        URI resource=origin.resolve(path);
        JSONObject doc=get(origin.resolve("/.well-known/oauth-protected-resource"+path));
        URI issuer=issuer(origin,resource,doc);
        String suffix=issuer.getRawPath().replaceAll("/+$","");
        JSONObject metadata=get(origin.resolve("/.well-known/oauth-authorization-server"+suffix));
        return fromDocuments(origin,name,doc,metadata);
    }
    private static URI issuer(URI origin,URI resource,JSONObject doc) throws Exception{
        URI advertised=URI.create(doc.getString("resource"));
        if(!same(origin,advertised) || !resource.getRawPath().equals(advertised.getRawPath()) ||
                !contains(doc.optJSONArray("scopes_supported"),"publish"))
            throw new IOException("Relay does not advertise this publisher resource");
        JSONArray servers=doc.getJSONArray("authorization_servers");
        if(servers.length()!=1)throw new IOException("Unexpected authorization issuer");
        URI issuer=URI.create(servers.getString(0));
        if(!same(origin,issuer))throw new IOException("Unexpected authorization issuer");
        return issuer;
    }
    static PublisherLoginOptions fromDocuments(URI origin,String name,JSONObject doc,JSONObject metadata) throws Exception{
        PublisherConfig.target(name,origin.getHost());
        if(!same(origin,origin))throw new IOException("HTTPS relay required");
        URI issuer=issuer(origin,origin.resolve("/tunnel/"+name),doc);
        if(!issuer.equals(URI.create(metadata.getString("issuer"))))throw new IOException("Unexpected authorization issuer");
        endpoint(origin,metadata,"token_endpoint");endpoint(origin,metadata,"authorization_endpoint");
        boolean registration=!metadata.isNull("registration_endpoint")&&endpoint(origin,metadata,"registration_endpoint")!=null;
        JSONArray grants=metadata.optJSONArray("grant_types_supported");
        boolean device=registration && !metadata.isNull("device_authorization_endpoint")
                && endpoint(origin,metadata,"device_authorization_endpoint")!=null
                && (grants==null||contains(grants,"urn:ietf:params:oauth:grant-type:device_code"));
        JSONObject binding=doc.optJSONObject("ssmcp_connection_name");
        boolean mobile=device && metadata.optBoolean("ssmcp_mobile_device_approval")
                && binding!=null && "registered".equals(binding.optString("status"));
        return new PublisherLoginOptions(device,mobile,registration&&(grants==null||contains(grants,"authorization_code")));
    }
}
