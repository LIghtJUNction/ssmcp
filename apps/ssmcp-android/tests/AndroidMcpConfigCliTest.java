package app.ssmcp.relay;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import org.json.JSONObject;

/** Integration tests against an actual CLI binary, never a live publisher config. */
public final class AndroidMcpConfigCliTest {
    private static void check(boolean ok,String description){if(!ok)throw new AssertionError(description);}
    private static String run(String cli,Path file,String op,String input)throws Exception{
        List<String> command=new ArrayList<>(Arrays.asList(cli,"-F",file.toString(),"config"));
        Collections.addAll(command,op.split(" "));
        Process process=new ProcessBuilder(command).redirectErrorStream(true).start();
        try(OutputStream out=process.getOutputStream()){out.write(input.getBytes(StandardCharsets.UTF_8));}
        ByteArrayOutputStream buffer=new ByteArrayOutputStream();
        try(InputStream in=process.getInputStream()){
            byte[] bytes=new byte[4096];for(int n;(n=in.read(bytes))!=-1;)buffer.write(bytes,0,n);
        }
        String result=buffer.toString("UTF-8");
        if(process.waitFor()!=0){System.err.println("Rejected "+op);return null;}
        return result;
    }
    static void write(Path file,String data)throws Exception{Files.write(file,data.getBytes(StandardCharsets.UTF_8));}
    static String read(Path file)throws Exception{return new String(Files.readAllBytes(file),StandardCharsets.UTF_8);}
    public static void main(String[] args)throws Exception{
        if(args.length!=2)throw new IllegalArgumentException("CLI path and empty private temp dir required");
        Path root=Paths.get(args[1]);
        check(Files.isDirectory(root),"fixture directory");
        try(java.nio.file.DirectoryStream<Path> entries=Files.newDirectoryStream(root)){
            check(!entries.iterator().hasNext(),"empty fixture directory required");
        }
        Path file=root.resolve("config.toml"),fragments=root.resolve("config.d");
        Files.createDirectory(fragments);
        String initial="# retained comment\npublisher_name = \"isolated-fixture\"\n[mounts]\n\"/keep\" = {source = \".\", mode = \"0555\"}\n";
        Path dropin=fragments.resolve("20-keep.toml");
        String drop="# retained drop-in\n[mounts]\n\"/keep2\" = {source = \".\", mode = \"0555\"}\n";
        write(file,initial);write(dropin,drop);
        AndroidMcpPlan.Runner backend=(op,request)->run(args[0],file,op,request);
        JSONObject before=AndroidMcpPlan.tree(backend);
        Path token=root.resolve(AndroidMcpPlan.TOKEN);
        write(token,"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n");
        Files.setPosixFilePermissions(token,java.nio.file.attribute.PosixFilePermissions.fromString("rw-------"));
        check("configured".equals(AndroidMcpPlan.configure(before,backend)),"fresh configuration");
        String saved=read(file);
        check(AndroidMcpPlan.managed(backend),"managed private token declaration");
        check(saved.contains("# retained comment")&&read(dropin).equals(drop),"original content and drop-in preserved");
        check("existing_http".equals(AndroidMcpPlan.configure(AndroidMcpPlan.tree(backend),backend)),"idempotent retry");
        check(saved.equals(read(file)),"no repeated write");
        check(backend.call("validate","")!=null,"combined config validates");
        check(backend.call("get /mounts/~1keep","")!=null && backend.call("get /mounts/~1keep2","")!=null,"unrelated mounts retained");
        // A racing edit after the snapshot invalidates the old plan.
        write(file,initial);
        before=AndroidMcpPlan.tree(backend);
        write(file,initial+"# concurrent edit\n");
        String raced=read(file);
        check("config_changed".equals(AndroidMcpPlan.configure(before,backend)),"stale revision");
        check(read(file).equals(raced),"racing edit preserved");
        // HTTP configuration must remain unchanged, irrespective of CLI support.
        write(file,"publisher_name = \"fixture\"\n[mounts]\n\"/android\" = \"resource:/local/android\"\n"+
                "[resources.\"/local/android\"]\ntype = \"streamable-http\"\nurl = \"http://127.0.0.1:17843/mcp\"\n");
        String http=read(file);
        check("existing_http".equals(AndroidMcpPlan.configure(AndroidMcpPlan.tree(backend),backend)),"HTTP idempotence");
        check(read(file).equals(http),"HTTP untouched");
        write(file,initial+"\n[mounts.\"/android\"]\nsource = \".\"\nmode = \"0555\"\n");
        String conflict=read(file);
        check("conflict".equals(AndroidMcpPlan.configure(AndroidMcpPlan.tree(backend),backend)),"mount conflict");
        check(read(file).equals(conflict),"conflict untouched");
        System.out.println("PASS atomic HTTP config save: fresh, retry, stale revision, existing HTTP, conflicting mount");
    }
}
