package app.ssmcp.relay;
public final class DeviceApprovalTest {
    static final String PAGE="https://ssmcp.example/oauth/device";
    static void check(boolean condition){if(!condition)throw new AssertionError();}
    static void reject(String value){
        try{DeviceApproval.parse(value,PAGE);throw new AssertionError("invalid input accepted");}
        catch(IllegalArgumentException expected){}
    }
    public static void main(String[] args){
        DeviceApproval a=DeviceApproval.parse(" abcd efgh ",PAGE);
        check(a.url.equals(PAGE+"?user_code=ABCD-EFGH") && !a.differentIssuer);
        check(!DeviceApproval.parse("https://SSMCP.example:443/oauth/device?user_code=ABCD-EFGH",PAGE).differentIssuer);
        check(DeviceApproval.parse("HTTPS://ssmcp.example/oauth/device?user_code=ABCD-EFGH",PAGE).url.startsWith("https://"));
        DeviceApproval hosted=DeviceApproval.parse("https://api.example/ssmcp/oauth/device?user_code=ABCD-EFGH",PAGE);
        check(hosted.differentIssuer && hosted.url.startsWith("https://api.example/ssmcp/"));
        check(DeviceApproval.parse("https://ssmcp.example/ssmcp/oauth/device?user_code=ABCD-EFGH",PAGE).differentIssuer);
        check(DeviceApproval.parse("https://worker.example/oauth/verify?user_code=ABCD-EFGH",PAGE).differentIssuer);
        for(String s:new String[]{"ABCD", "ABCD-0FGH","http://evil.example/oauth/device?user_code=ABCD-EFGH",
            "https://ssmcp.example@evil.example/oauth/device?user_code=ABCD-EFGH",
            "https://ssmcp.example/oauth/device?user_code=ABCD-EFGH&next=evil",
            "https://ssmcp.example/oauth/device?user_code=ABCD-EFGH#x",
            "https://ssmcp.example/oauth/authorize?user_code=ABCD-EFGH",
            "https://ssmcp.example/oauth/device?device_code=SECRET",
            "https://ssmcp.example/oauth/device?user_code=ABCD%2DEFGH"}) reject(s);
        System.out.println("DeviceApprovalTest OK");
    }
}
