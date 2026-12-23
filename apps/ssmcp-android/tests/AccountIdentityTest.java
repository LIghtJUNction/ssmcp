package app.ssmcp.relay;

import com.sun.net.httpserver.HttpServer;
import java.io.IOException;
import java.net.InetSocketAddress;
import java.util.Collections;

public class AccountIdentityTest {
    static final String A=String.join("",Collections.nCopies(43,"a"));
    static final String B=String.join("",Collections.nCopies(43,"b"));
    interface Check{void run() throws Exception;}
    static void denied(Check f) throws Exception{
        try{f.run();throw new AssertionError("accepted");}catch(IOException expected){}
    }
    public static void main(String[] args) throws Exception{
        AccountIdentity.checkTarget(false,false,false,Collections.emptyList());
        AccountIdentity.checkTarget(false,false,true,Collections.singletonList(A));
        AccountIdentity.checkTarget(true,true,false,Collections.singletonList(B));
        denied(()->AccountIdentity.checkTarget(true,false,false,Collections.emptyList()));
        denied(()->AccountIdentity.checkTarget(false,true,true,Collections.emptyList()));
        denied(()->AccountIdentity.checkTarget(false,false,false,Collections.singletonList(A)));
        AccountIdentity.check("", "", Collections.emptyList(),false);
        AccountIdentity.check("",A,Collections.singletonList(B),true);
        AccountIdentity.check(A,A,Collections.singletonList(B),false);
        denied(()->AccountIdentity.check(A,B,Collections.emptyList(),false));
        denied(()->AccountIdentity.check("",A,Collections.singletonList(A),true));
        denied(()->AccountIdentity.check("",A,Collections.singletonList(""),true));
        denied(()->AccountIdentity.check("","",Collections.emptyList(),true));
        denied(()->AccountIdentity.check("","",Collections.singletonList(B),false));
        HttpServer server=HttpServer.create(new InetSocketAddress("127.0.0.1",0),0);
        server.createContext("/mcp",exchange->{
            if(!"HEAD".equals(exchange.getRequestMethod()))throw new AssertionError("not HEAD");
            String token=exchange.getRequestHeaders().getFirst("Authorization");
            int status=204;
            if("Bearer a".equals(token))exchange.getResponseHeaders().set(AccountIdentity.HEADER,A);
            else if("Bearer b".equals(token))exchange.getResponseHeaders().set(AccountIdentity.HEADER,B);
            else if("Bearer bad".equals(token))exchange.getResponseHeaders().set(AccountIdentity.HEADER,"bad");
            else if("Bearer redirect".equals(token)){status=302;exchange.getResponseHeaders().set("Location","/leak");}
            else status=405;
            exchange.sendResponseHeaders(status,-1);exchange.close();
        });
        server.createContext("/leak",e->{throw new AssertionError("redirect followed");});
        server.start();
        try{
            String endpoint="http://127.0.0.1:"+server.getAddress().getPort()+"/mcp";
            if(!A.equals(AccountIdentity.verify(endpoint,"a",true)))throw new AssertionError();
            if(!B.equals(AccountIdentity.verify(endpoint,"b",true)))throw new AssertionError();
            if(!"".equals(AccountIdentity.verify(endpoint,"legacy",false)))throw new AssertionError();
            denied(()->AccountIdentity.verify(endpoint,"legacy",true));
            denied(()->AccountIdentity.verify(endpoint,"bad",false));
            denied(()->AccountIdentity.verify(endpoint,"redirect",false));
            denied(()->AccountIdentity.verify(endpoint+"/scoped","a",true));
        }finally{server.stop(0);}
        System.out.println("AccountIdentityTest PASS");
    }
}
