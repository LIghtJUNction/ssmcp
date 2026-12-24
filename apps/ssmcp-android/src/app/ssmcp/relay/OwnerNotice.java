package app.ssmcp.relay;

import java.net.URI;

final class OwnerNotice {
    static boolean valid(String kind,String status,String title,long expires){
        // Device rows are already rendered by the original native approval list.
        return ("resource_request".equals(kind)||"authorization".equals(kind)||"revocation".equals(kind))
                && ("pending".equals(status)||"handled".equals(status)||"expired".equals(status))
                && title!=null && !title.trim().isEmpty() && title.length()<=256
                && title.chars().noneMatch(Character::isISOControl) && expires>0;
    }
    static boolean reviewLink(String origin,String value){return actionId(origin,value)!=null;}
    static String actionId(String origin,String value){
        try{
            URI base=URI.create(origin),link=URI.create(value);
            boolean exact="https".equalsIgnoreCase(base.getScheme()) && "https".equalsIgnoreCase(link.getScheme())
                    && base.getHost()!=null && base.getHost().equalsIgnoreCase(link.getHost())
                    && base.getPort()==link.getPort() && link.getRawUserInfo()==null
                    && link.getRawQuery()==null && link.getRawFragment()==null
                    && link.getRawPath()!=null && link.getRawPath().matches("/(?:_/actions|account/actions)/[a-f0-9]{32}");
            return exact?link.getRawPath().substring(link.getRawPath().lastIndexOf('/')+1):null;
        }catch(IllegalArgumentException | NullPointerException malformed){return null;}
    }
}
