package app.ssmcp.relay;

import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.nio.file.attribute.PosixFilePermissions;
import org.json.*;

/** Exercise the real file protocol in a private temporary directory, without su. */
public final class SudoRequestTest {
    private static final String ID="0123456789abcdef0123456789abcdef";
    private static void check(boolean ok){if(!ok)throw new AssertionError();}

    private static int simulate(Path dir,String command) throws Exception{
        String uid=Files.getAttribute(dir,"unix:uid").toString();
        String script=command.replace("export PATH=/system/bin:/system/xbin","export PATH=/usr/bin:/bin")
                .replace("cd /data/adb/ssmcp/run","cd \"$1\"")
                .replace("test \"$(id -u)\" = 0","test \"$(id -u)\" = "+uid)
                .replace(" = 0:"," = "+uid+":");
        return new ProcessBuilder("sh","-c",script,"test",dir.toString()).inheritIO().start().waitFor();
    }
    public static void main(String[] args) throws Exception {
        for(String bad:new String[]{null,"",ID+";",ID.toUpperCase(),ID+"\n","../"+ID,ID.substring(1)}){
            check(!SudoRequest.valid(bad,"device"));
            try{SudoRequest.readCommand(bad,"device");throw new AssertionError();}
            catch(IllegalArgumentException expected){}
        }
        check(!SudoRequest.valid(ID,null) && !SudoRequest.valid(ID,"none"));
        for(String mode:new String[]{"biometric","credential","device"}){
            String raw=new JSONObject().put("mode",mode).put("argv",new JSONArray().put("/system/bin/id")).toString();
            check(SudoRequest.parse(ID,mode,raw).command.equals("\"/system/bin/id\""));
            check(SudoRequest.parse(ID,mode.equals("device")?"biometric":"device",raw)==null);
        }
        for(String argv:new String[]{"[]","[false]","[\"\"]","[null]","[\"ok\",42]","[\"a\\u0000b\"]","{}"})
            check(SudoRequest.parse(ID,"device","{\"mode\":\"device\",\"argv\":"+argv+"}")==null);
        String raw=new JSONObject().put("mode","device").put("argv",new JSONArray()
                .put("/system/bin/echo").put("").put("雪 a").put("x\n\u202e\"\\").put("$(untrusted)")).toString()+"\n";
        SudoRequest request=SudoRequest.parse(ID,"device",raw);
        check(request.command.equals("\"/system/bin/echo\" \"\" \"雪 a\" \"x\\u000a\\u202e\\\"\\\\\" \"$(untrusted)\""));
        check(!request.replyCommand(true).contains("untrusted"));
        Path dir=Files.createTempDirectory("ssmcp-sudo-test");
        Path file=dir.resolve(ID+".json"),reply=dir.resolve(ID+".reply");
        try{
            check(simulate(dir,request.replyCommand(true))!=0);
            Files.write(file,raw.getBytes(StandardCharsets.UTF_8));
            Files.setPosixFilePermissions(file,PosixFilePermissions.fromString("rw-r--r--"));
            check(simulate(dir,request.replyCommand(true))!=0);
            Files.setPosixFilePermissions(file,PosixFilePermissions.fromString("rw-------"));
            Files.write(file,"{}".getBytes(StandardCharsets.UTF_8));
            check(simulate(dir,request.replyCommand(true))!=0 && !Files.exists(reply));
            Files.write(file,raw.getBytes(StandardCharsets.UTF_8));
            check(simulate(dir,request.replyCommand(false))==0);
            check(simulate(dir,request.replyCommand(true))!=0);
            check(new String(Files.readAllBytes(reply),StandardCharsets.UTF_8).equals("denied\n"));
            Files.delete(reply);
            check(simulate(dir,request.replyCommand(true))==0);
            check(new String(Files.readAllBytes(reply),StandardCharsets.UTF_8).equals("approved\n"));
        }finally{
            Files.deleteIfExists(file);Files.deleteIfExists(reply);Files.deleteIfExists(dir);
        }
        System.out.println("PASS sudo request modes, argument display, private files and one-shot decisions");
    }
}
