package app.ssmcp.relay;

import java.net.URI;
import java.util.Locale;

/** A short code belongs to exactly one issuer; complete links retain that issuer.
 * Never forward an app token or discover a relay by broadcasting a short code. */
final class DeviceApproval {
    final String url, origin, path;
    final boolean differentIssuer;
    private DeviceApproval(String url, URI target, URI expected) {
        this.url=url;
        origin=target.getScheme().toLowerCase(Locale.ROOT)+"://"+target.getRawAuthority();
        path=target.getRawPath();
        differentIssuer=!sameIssuer(target,expected);
    }
    private static int port(URI u){return u.getPort()<0?443:u.getPort();}
    private static boolean sameIssuer(URI a,URI b){
        return a.getScheme().equalsIgnoreCase(b.getScheme())
                && a.getHost().equalsIgnoreCase(b.getHost())
                && port(a)==port(b) && a.getRawPath().equals(b.getRawPath());
    }
    static DeviceApproval parse(String input,String expectedUrl) {
        if(input==null || input.length()>1024) throw new IllegalArgumentException();
        URI expected=URI.create(expectedUrl);
        String value=input.trim();
        if(value.regionMatches(true,0,"https://",0,8)){
            URI u=URI.create(value);
            if(!"https".equalsIgnoreCase(u.getScheme()) || u.getHost()==null
                    || u.getRawUserInfo()!=null || u.getRawFragment()!=null
                    || u.getPort()==0 || u.getPort()>65535
                    || !("/oauth/device".equals(u.getRawPath())
                        || "/ssmcp/oauth/device".equals(u.getRawPath())
                        || "/oauth/verify".equals(u.getRawPath()))
                    || u.getRawQuery()==null
                    || !u.getRawQuery().matches("user_code=[A-Za-z0-9-]{1,64}"))
                throw new IllegalArgumentException();
            return new DeviceApproval("https://"+u.getRawAuthority()+u.getRawPath()+"?"+u.getRawQuery(),u,expected);
        }
        String raw=value.replaceAll("[-\\s]","").toUpperCase(Locale.ROOT);
        if(!raw.matches("[A-HJ-NP-Z2-9]{8}")) throw new IllegalArgumentException();
        return new DeviceApproval(expectedUrl+"?user_code="+raw.substring(0,4)+"-"+raw.substring(4),expected,expected);
    }
}
