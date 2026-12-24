package app.ssmcp.relay;

import com.sun.net.httpserver.HttpServer;
import java.io.IOException;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONObject;

/** Actual JVM loopback MCP transport: explicit FHS vs old relay, no mutation or fallback. */
public final class FhsNavigationTest {
    private static final String VERSION="2026-07-28";
    private static final String PREFIX="io.modelcontextprotocol/";
    public static void main(String[] args) throws Exception {
        for(String mode:Arrays.asList("legacy-error","legacy-root-only","legacy-preview","partial","full","denied","malformed","bad-entry","duplicate","bad-range","downgrade","direct"))check(mode);
        assert FhsLayout.listMode("fhs-list")&&FhsLayout.fileMode("fhs-file");
        assert FhsLayout.projected("fhs-list")&&!FhsLayout.projected("list");
        assert FhsLayout.manualLegacyRoot("home",0)&&FhsLayout.manualLegacyRoot("fhs-list",-1);
        assert !FhsLayout.manualLegacyRoot("home",1)&&!FhsLayout.manualLegacyRoot("list",-1);
        try{FhsLayout.child("/mnt","../foreign");throw new AssertionError();}catch(IOException expected){}
        System.out.println("PASS real MCP capability and read-only FHS navigation, old/partial compatibility, permission and malformed path isolation");
    }
    private static JSONObject entry(String name,String path){
        return new JSONObject().put("name",name).put("path",path).put("kind","directory").put("mode","0555");
    }
    private static JSONObject error(String message){
        return new JSONObject().put("isError",true).append("content",new JSONObject().put("type","text").put("text",message));
    }
    private static JSONObject contract(String mode){
        JSONObject data=new JSONObject().put("schema",1).put("active","legacy")
                .put("supported",new JSONArray().put("legacy")).put("preview_only",new JSONArray().put("fhs"));
        if(!mode.equals("legacy-preview")){
            boolean partial=mode.equals("partial");
            JSONArray ops=new JSONArray().put("ls").put("stat");
            if(!partial)ops.put("read");
            data.put("read_only_projection",new JSONObject().put("schema",mode.equals("malformed")?"2":Integer.valueOf(2))
                    .put("envelope","layout read").put("views",new JSONArray().put("fhs"))
                    .put("operations",ops).put("mount_read_only",!partial));
        }
        return new JSONObject().put("structuredContent",data);
    }
    private static void check(String mode)throws Exception{
        HttpServer server=HttpServer.create(new InetSocketAddress("127.0.0.1",0),0);
        List<String> commands=new ArrayList<>();
        server.createContext("/mcp",exchange->{
            try{
                JSONObject rpc=new JSONObject(new String(exchange.getRequestBody().readAllBytes(),StandardCharsets.UTF_8));
                String method=rpc.getString("method");
                JSONObject result=new JSONObject();
                switch(method){
                    case "server/discover":
                        result.put("capabilities",new JSONObject().put("tools",new JSONObject()))
                                .append("supportedVersions",VERSION).put("_meta",new JSONObject().put(PREFIX+"serverInfo",
                                        new JSONObject().put("name",mode.equals("direct")?"ssmcpd":"ssmcp-filesystem")));
                        break;
                    case "tools/list":result.append("tools",new JSONObject().put("name","shell"));break;
                    case "tools/call":
                        String command=rpc.getJSONObject("params").getJSONObject("arguments").getString("command");
                        commands.add(command);
                        if(command.equals("layout")){
                            if(mode.equals("legacy-error")||mode.equals("legacy-root-only"))result=error("unknown command; run help");
                            else if(mode.equals("denied"))result=error("Permission denied").put("structuredContent",new JSONObject().put("errno",13));
                            else result=contract(mode);
                        }else if(command.startsWith("layout read ")){
                            JSONObject args=new JSONObject(command.substring("layout read ".length()));
                            assert args.getInt("schema")==2&&"fhs".equals(args.getString("view"));
                            String path=args.getString("path"),op=args.getString("op");
                            if(mode.equals("downgrade"))result=error("read-only virtual layout is not enabled");
                            else if(path.equals("/home/other"))result=error("Permission denied").put("structuredContent",new JSONObject().put("errno",13));
                            else if(op.equals("ls")){
                                JSONArray items=new JSONArray();
                                if(path.equals("/")){items.put(entry("home","/home")).put(entry("mnt","/mnt"));if(mode.equals("duplicate"))items.put(entry("home","/home"));}
                                else if(path.equals("/mnt"))items.put(entry("phone",mode.equals("bad-entry")?"/_hosts/phone":"/mnt/phone").put("can_manage",true));
                                else throw new AssertionError(path);
                                result.put("structuredContent",new JSONObject().put("path",path).put("kind","directory").put("entries",items));
                            }else if(op.equals("read")){
                                assert path.equals("/mnt/phone/docs/readme")&&args.getInt("offset")==0&&"base64".equals(args.getString("encoding"));
                                result.put("structuredContent",new JSONObject().put("path",path).put("base64","Zml4dHVyZQ==")
                                        .put("offset",0).put("next_offset",mode.equals("bad-range")?(Object)Double.valueOf(7.5):Integer.valueOf(7)).put("size",7).put("eof",true));
                            }else throw new AssertionError(op);
                        }else if(command.startsWith("ls ")){
                            assert mode.equals("legacy-error")||mode.equals("legacy-root-only")||mode.equals("legacy-preview")||mode.equals("partial")||mode.equals("direct");
                            String path=new JSONObject(command.substring(3)).getString("path");
                            if(mode.equals("legacy-root-only")&&path.equals("/_hosts"))result=error("No such directory").put("structuredContent",new JSONObject().put("errno",2));
                            else result.put("structuredContent",new JSONObject().put("path",path).put("entries",new JSONArray().put(entry("phone",path.equals("/")?"/phone":path+"/phone"))));
                        }else throw new AssertionError(command);
                        break;
                    default:throw new AssertionError(method);
                }
                result.put("resultType","complete");
                byte[] payload=new JSONObject().put("jsonrpc","2.0").put("id",rpc.get("id")).put("result",result).toString().getBytes(StandardCharsets.UTF_8);
                exchange.getResponseHeaders().set("Content-Type","application/json");
                exchange.sendResponseHeaders(200,payload.length);exchange.getResponseBody().write(payload);
            }finally{exchange.close();}
        });
        server.start();
        try(Mcp client=new Mcp("http://127.0.0.1:"+server.getAddress().getPort()+"/mcp","fixture")){
            if(mode.equals("denied")){
                try{client.layout();throw new AssertionError("denied");}catch(Mcp.Denied expected){}
                assert commands.equals(Arrays.asList("layout"));
                return;
            }
            if(mode.equals("malformed")){
                try{client.layout();throw new AssertionError("malformed");}catch(IOException expected){}
                assert commands.equals(Arrays.asList("layout"));
                return;
            }
            if(mode.equals("legacy-root-only")){
                assert !client.layout();
                try{client.list("/_hosts");throw new AssertionError("old root-only relay");}catch(IOException expected){}
                assert commands.size()==2&&commands.get(1).contains("/_hosts");
                assert FhsLayout.manualLegacyRoot("home",0);
                // Only the explicit error-page action enters the original mount root.
                assert client.list("/").getJSONObject(0).getString("path").equals("/phone");
                assert commands.size()==3;
                return;
            }
            if(mode.equals("legacy-error")||mode.equals("legacy-preview")||mode.equals("partial")||mode.equals("direct")){
                assert !client.layout();
                int n=commands.size();
                try{client.listFhs("/");throw new AssertionError("unavailable");}catch(Mcp.FhsUnavailable expected){}
                assert commands.size()==n;
                // Compatibility traversal is an explicit distinct user operation.
                JSONArray list=client.list(mode.equals("direct")?"/":"/_hosts");
                assert list.length()==1;
                return;
            }
            assert client.layout();
            if(mode.equals("downgrade")){
                try{client.listFhs("/");throw new AssertionError("downgrade");}catch(Mcp.FhsUnavailable expected){}
                assert commands.size()==2&&commands.get(1).startsWith("layout read ");
                return;
            }
            if(mode.equals("duplicate")){
                try{client.listFhs("/");throw new AssertionError("duplicate");}catch(IOException expected){}
                return;
            }
            JSONArray roots=client.listFhs("/");
            assert roots.length()==2&&roots.getJSONObject(0).getString("path").equals("/home")
                    &&roots.getJSONObject(1).getString("path").equals("/mnt");
            if(mode.equals("bad-entry")){
                try{client.listFhs("/mnt");throw new AssertionError("bad entry");}catch(IOException expected){}
                return;
            }
            JSONArray devices=client.listFhs("/mnt");
            assert "/mnt/phone".equals(devices.getJSONObject(0).getString("path"))&&!devices.getJSONObject(0).has("can_manage");
            try{client.listFhs("/home/other");throw new AssertionError("foreign home");}catch(Mcp.Denied expected){}
            if(mode.equals("bad-range")){
                try{client.readFhs("/mnt/phone/docs/readme");throw new AssertionError("bad range");}catch(IOException expected){}
            }else assert client.readFhs("/mnt/phone/docs/readme").equals("fixture");
            assert commands.get(0).equals("layout");
            for(int i=1;i<commands.size();i++)assert commands.get(i).startsWith("layout read ");
        }finally{server.stop(0);}
    }
}
