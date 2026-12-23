package app.ssmcp.relay;

public final class PublisherConfigTest {
    private static void expect(boolean value){if(!value)throw new AssertionError();}
    private static void reject(String input){
        try{PublisherConfig.parse(input);throw new AssertionError("unexpected configuration");}
        catch(IllegalArgumentException expected){}
    }
    public static void main(String[] args){
        String portable=PublisherConfig.template(PublisherConfig.HOSTNAME);
        PublisherConfig automatic=PublisherConfig.parse(portable);
        expect(automatic.device.equals(PublisherConfig.HOSTNAME) && automatic.document.equals(portable));
        expect(automatic.runtime("alice","relay.example",443).contains(PublisherConfig.HOSTNAME));
        reject(portable.replace(PublisherConfig.HOSTNAME,"${OTHER}"));
        reject(portable.replace(PublisherConfig.HOSTNAME,"prefix-"+PublisherConfig.HOSTNAME));
        String shared=PublisherConfig.template("phone-1");
        PublisherConfig base=PublisherConfig.parse(shared);
        expect(base.document.equals(shared));
        expect(base.device.equals("phone-1") && base.count==1);
        String second=shared+"# custom mount\n"+PublisherConfig.entry("notes","notes","0555");
        PublisherConfig multi=PublisherConfig.parse(second);
        expect(multi.count==2 && multi.document.contains("\"/notes\""));
        expect(multi.runtime("alice","one.example",443).endsWith("[hosts.\"alice@one.example\"]\nserver_port = 443\n"));
        expect(!multi.runtime("bob","two.example",8443).contains("alice"));
        expect(multi.runtime("bob","two.example",8443).contains("server_port = 8443"));
        expect(PublisherConfig.parse(multi.document).document.equals(multi.document));
        reject(shared+PublisherConfig.entry("files","notes","0755"));
        reject(shared.replace("shared","../outside"));
        reject(shared.replace("0755","7777"));
        reject(shared.replace("phone-1","default"));
        reject(shared+"[background]\ntarget = \"other@other.example\"");
        try{multi.runtime("alice","example.com/path",443);throw new AssertionError();}
        catch(IllegalArgumentException expected){}
        try{multi.runtime("alice","example.com",0);throw new AssertionError();}
        catch(IllegalArgumentException expected){}
        expect("--device-code".equals(PublisherConfig.loginFlag(null)));
        expect("--device-code".equals(PublisherConfig.loginFlag("device-code")));
        expect("--mobile".equals(PublisherConfig.loginFlag("mobile")));
        expect("--browser".equals(PublisherConfig.loginFlag("oauth")));
        try{PublisherConfig.loginFlag("--exec arbitrary");throw new AssertionError();}
        catch(IllegalArgumentException expected){}
        System.out.println("PASS shared publisher template, mount validation, per-launch targets and fixed sign-in modes");
    }
}
