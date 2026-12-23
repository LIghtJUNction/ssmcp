package app.ssmcp.relay;

import java.io.IOException;
import java.net.HttpURLConnection;
import java.net.URI;
import java.util.Collection;

/** Origin-local identity asserted by the authenticated relay, never parsed from a token. */
final class AccountIdentity {
    static final String HEADER="SSMCP-Account-Identity";
    static final String FIELD="verified_account_identity";
    static boolean valid(String value){return value!=null && value.matches("[A-Za-z0-9_-]{43}");}
    static String verify(String endpoint,String bearer,boolean required) throws IOException {
        if(bearer==null||!bearer.matches("[!-~]+"))throw new IOException("Invalid MCP access token");
        URI uri=URI.create(endpoint);
        if(!"/mcp".equals(uri.getRawPath())){
            if(required)throw new IOException("Account verification requires the relay's root /mcp address");
            return "";
        }
        HttpURLConnection h=(HttpURLConnection)uri.toURL().openConnection();
        try{
            h.setRequestMethod("HEAD");h.setInstanceFollowRedirects(false);h.setUseCaches(false);
            h.setConnectTimeout(8000);h.setReadTimeout(10000);
            h.setRequestProperty("Authorization","Bearer "+bearer);
            int status;
            try{status=h.getResponseCode();}
            catch(IOException unavailable){if(!required)return "";throw unavailable;}
            String identity=h.getHeaderField(HEADER);
            if(status==204 && valid(identity))return identity;
            if(!required && identity==null && ((status>=200 && status<300) || status==400 || status==401 ||
                    status==403 || status==404 || status==405 || status==501))return "";
            throw new IOException("Relay could not verify this account (HTTP "+status+")");
        }finally{h.disconnect();}
    }
    static void checkTarget(boolean existing,boolean active,boolean explicitAdd,Collection<String> siblings) throws IOException{
        if(existing && !active)throw new IOException("Account was removed. Add it again explicitly.");
        if(!existing && active)throw new IOException("Account identifier already exists");
        if(!existing && !explicitAdd && !siblings.isEmpty())throw new IOException("Relay already added. Choose Add another account.");
    }
    static void check(String previous,String candidate,Collection<String> siblings,boolean explicitAdd) throws IOException{
        if(!previous.isEmpty() && !previous.equals(candidate))
            throw new IOException("Wrong account. Select the original account in your browser.");
        if(explicitAdd || !siblings.isEmpty()){
            if(!valid(candidate))throw new IOException("This relay does not support verified multiple accounts");
            for(String sibling:siblings){
                if(!valid(sibling))throw new IOException("Sign in again to verify the existing account before adding another");
                if(candidate.equals(sibling))throw new IOException("This account is already added. Switch to it instead.");
            }
        }
    }
}
