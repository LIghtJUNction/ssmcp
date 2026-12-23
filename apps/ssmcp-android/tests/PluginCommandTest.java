package app.ssmcp.relay;

final class PluginCommandTest {
    private static void check(boolean value){if(!value)throw new AssertionError();}
    private static void reject(String verb,String id,int size){
        try{PluginCommand.build(verb,id,size);throw new AssertionError("accepted invalid operation");}
        catch(IllegalArgumentException expected){}
    }
    public static void main(String[] args){
        if(args.length==4&&args[0].equals("--command")){
            System.out.print(PluginCommand.build(args[1],args[2],Integer.parseInt(args[3])));
            return;
        }
        if(args.length==4&&args[0].equals("--review")){
            System.out.print(PluginCommand.reviewed(args[1],args[2],args[3]));return;
        }
        if(args.length==4&&args[0].equals("--port")){
            System.out.print(PluginCommand.configurePort(args[1],Integer.parseInt(args[2]),Integer.parseInt(args[3])));return;
        }
        check(PluginCommand.id("p2mcp"));check(PluginCommand.id("desktop-commander"));
        for(String bad:new String[]{"", "../x","a;id","a\na","UPPER","-a","a-","a b","a'","a$(id)","a/dir"})check(!PluginCommand.id(bad));
        check(PluginCommand.build("list","",0).contains("plugin list"));
        check(PluginCommand.build("search","",0).contains("plugin search"));
        check(PluginCommand.build("registry","p2mcp",0).contains("inspect p2mcp --registry"));
        check(PluginCommand.build("install","",100).contains("install \"$f\""));
        check(!PluginCommand.build("install","",100).contains("--enable"));
        check(PluginCommand.build("enable","p2mcp",100).contains("cmp -s - \"$f\""));
        check(PluginCommand.build("enable","p2mcp",100).contains("enable p2mcp --yes"));
        check(PluginCommand.build("update","p2mcp",100).contains("update p2mcp \"$f\" --yes"));
        check(PluginCommand.build("remove","p2mcp",0).contains("remove p2mcp"));
        check(PluginCommand.build("disable","p2mcp",0).contains("disable p2mcp"));
        check(PluginCommand.build("inspect-file","",100).contains("inspect \"$f\""));
        String digest="0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        check(PluginCommand.fingerprint(digest));check(!PluginCommand.fingerprint(digest+";id"));
        check(PluginCommand.reviewed("enable-exact","p2mcp",digest).contains("enable-exact p2mcp "+digest+" --yes"));
        check(!PluginCommand.reviewed("enable-exact","p2mcp",digest).contains("cat >"));
        check(PluginCommand.reviewed("install-reviewed","p2mcp",digest).contains("install-reviewed p2mcp "+digest));
        check(PluginCommand.build("registry-reviewed","p2mcp",0).contains("--registry --fingerprint"));
        check(PluginCommand.build("update-preview-reviewed","p2mcp",0).contains("--update --fingerprint"));
        check(PluginCommand.build("inspect-file-reviewed","",20).contains("inspect --fingerprint -- \"$f\""));
        check(PluginCommand.build("runtimes","",0).contains("plugin runtimes"));
        check(PluginCommand.configurePort("p2mcp",7330,7399).contains("configure p2mcp port 7330 7399"));
        for(String bad:new String[]{"","bad;id","0123",digest.toUpperCase(java.util.Locale.ROOT)}){
            try{PluginCommand.reviewed("enable-exact","p2mcp",bad);throw new AssertionError("accepted bad fingerprint");}
            catch(IllegalArgumentException expected){}
        }
        for(int bad:new int[]{0,-1,65536}){
            try{PluginCommand.configurePort("p2mcp",7330,bad);throw new AssertionError("accepted bad port");}
            catch(IllegalArgumentException expected){}
        }
        reject("exec","p2mcp",0);reject("publish","p2mcp",0);reject("enable","p2mcp",0);
        reject("list","p2mcp",0);reject("remove","p2mcp;id",0);reject("install","",0);
        reject("install","",PluginCommand.LIMIT+1);reject("inspect","../etc/passwd",0);
        System.out.println("PluginCommandTest passed");
    }
}
