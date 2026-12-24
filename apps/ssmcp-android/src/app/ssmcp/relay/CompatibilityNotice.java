package app.ssmcp.relay;

import org.json.JSONObject;

/** Presentation only: use the existing handshake snapshot, never probe or grant access. */
final class CompatibilityNotice {
    enum Protocol { MODERN, LEGACY, UNKNOWN }
    final Protocol protocol;
    final String nativeVersion;
    final boolean olderNative;
    private CompatibilityNotice(Protocol protocol,String nativeVersion,boolean olderNative){
        this.protocol=protocol;this.nativeVersion=nativeVersion;this.olderNative=olderNative;
    }
    static CompatibilityNotice from(JSONObject info,String bundledCore){
        String agreed=info==null?"":info.optString("protocolVersion");
        Protocol protocol=Mcp.modernProtocol(agreed)?Protocol.MODERN:
                Mcp.legacyProtocol(agreed)?Protocol.LEGACY:Protocol.UNKNOWN;
        JSONObject server=info==null?null:info.optJSONObject("serverInfo");
        String version="";
        // Native version is self-reported. The Worker may report its shared
        // receiver implementation version, not its own release version.
        if(server!=null && "ssmcp-filesystem".equals(server.optString("name"))){
            Object raw=server.opt("version");
            if(raw instanceof String && ((String)raw).matches("[0-9]{1,6}\\.[0-9]{1,6}\\.[0-9]{1,6}(?:[-+][A-Za-z0-9.-]{1,32})?"))
                version=(String)raw;
        }
        return new CompatibilityNotice(protocol,version,older(version,bundledCore));
    }
    private static boolean older(String reported,String reference){
        String exact="[0-9]{1,6}\\.[0-9]{1,6}\\.[0-9]{1,6}";
        if(reported==null||reference==null||!reported.matches(exact)||!reference.matches(exact))return false;
        String[] a=reported.split("\\."),b=reference.split("\\.");
        for(int i=0;i<3;i++){
            int delta=Integer.compare(Integer.parseInt(a[i]),Integer.parseInt(b[i]));
            if(delta!=0)return delta<0;
        }
        return false;
    }
    static boolean offerLegacyRoot(Mcp.Diagnosis diagnosis,boolean explicitChoice){
        return diagnosis!=Mcp.Diagnosis.VERSION && explicitChoice;
    }
}
