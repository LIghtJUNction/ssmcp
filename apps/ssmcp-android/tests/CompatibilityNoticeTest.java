package app.ssmcp.relay;

import org.json.JSONObject;

final class CompatibilityNoticeTest {
    private static void check(boolean value){if(!value)throw new AssertionError();}
    private static JSONObject info(String protocol,String name,Object version){
        return new JSONObject().put("protocolVersion",protocol).put("serverInfo",
                new JSONObject().put("name",name).put("version",version));
    }
    private static CompatibilityNotice from(JSONObject value){return CompatibilityNotice.from(value,"0.30.15");}
    public static void main(String[] args){
        CompatibilityNotice modern=from(info("2026-07-28","ssmcp-filesystem","0.30.15"));
        check(modern.protocol==CompatibilityNotice.Protocol.MODERN && modern.nativeVersion.equals("0.30.15")&&!modern.olderNative);
        check(from(info("2026-07-28","ssmcp-filesystem","0.30.9")).olderNative);
        check(!from(info("2026-07-28","ssmcp-filesystem","0.30.16")).olderNative);
        check(!from(info("2026-07-28","ssmcp-filesystem","0.30.15-rc.1")).olderNative);
        check(!from(info("2026-07-28","ssmcpd","0.27.0")).olderNative);
        for(String date:new String[]{"2025-11-25","2025-06-18","2025-03-26"})
            check(from(info(date,"ssmcp-filesystem","0.30.11")).protocol==CompatibilityNotice.Protocol.LEGACY);
        check(from(null).protocol==CompatibilityNotice.Protocol.UNKNOWN);
        check(from(info("2099-01-01","ssmcpd","0.27.0")).protocol==CompatibilityNotice.Protocol.UNKNOWN);
        check(from(info("2026-07-28","ssmcpd","0.27.0")).nativeVersion.isEmpty());
        check(from(info("2026-07-28","ssmcp-filesystem","invalid\nvalue")).nativeVersion.isEmpty());
        check(from(info("2026-07-28","ssmcp-filesystem",15)).nativeVersion.isEmpty());
        check(!CompatibilityNotice.offerLegacyRoot(Mcp.Diagnosis.VERSION,true));
        check(CompatibilityNotice.offerLegacyRoot(Mcp.Diagnosis.UNAVAILABLE,true));
        check(!CompatibilityNotice.offerLegacyRoot(Mcp.Diagnosis.UNAVAILABLE,false));
        System.out.println("PASS compatibility display from negotiated protocol, native self-reported version, unknown status and no incompatible fallback");
    }
}
