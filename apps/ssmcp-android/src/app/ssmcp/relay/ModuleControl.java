package app.ssmcp.relay;

import java.io.*;
import java.util.concurrent.*;
import java.util.function.*;
import org.json.JSONObject;

/** Invoked on a worker thread, only after the user explicitly requests Root. */
final class ModuleControl {
    private ModuleControl(){}

    static final class Result {
        final String state,version,pid;
        final JSONObject traffic;
        final LocalConnections connections;
        private Result(String state,String version,String pid,JSONObject traffic,LocalConnections connections){this.state=state;this.version=version;this.pid=pid;this.traffic=traffic;this.connections=connections;}
        private Result(String state,String version,String pid){this(state,version,pid,null,null);}
        private Result(String state,String version){this(state,version,"");}
        private Result(String state){this(state,"");}

        // A valid module can be offline, e.g. while the user is fixing a login.
        boolean ready(){
            switch(state){
                case "connected":case "connecting":case "partial":case "stopped":case "failed":return true;
                default:return false;
            }
        }
        String label(Main a){
            String title="SSMCP "+version+(pid.isEmpty()?"":" · PID "+pid)+" · ";
            switch(state){
                case "connected":return title+a.lang("在线","Online");
                case "partial":return title+a.lang("部分在线","Partially connected");
                case "connecting":return title+a.lang("连接中","Connecting");
                case "stopped":return title+a.lang("已停止","Stopped");
                case "failed":return title+a.lang("连接失败，请检查模块配置与授权","Connection failed. Check module configuration and authorization.");
                case "no_su":return a.lang("无法调用 su，请检查 Magisk 或 KernelSU","Cannot run su. Check Magisk or KernelSU.");
                case "denied":return a.lang("未获得 Root 权限，请在 Magisk 或 KernelSU 中允许 SSMCP","Root denied. Allow SSMCP in Magisk or KernelSU.");
                case "timeout":return a.lang("Root 授权或模块操作超时，请重试","Root approval or module operation timed out. Try again.");
                case "missing":return a.lang("未安装 SSMCP 模块，请在 Magisk 或 KernelSU 中安装并重启手机","Install the SSMCP module in Magisk or KernelSU and restart the phone.");
                case "reboot":return a.lang("SSMCP 模块等待生效，请重启手机后再识别","SSMCP module pending. Restart the phone and try again.");
                case "removed":return a.lang("SSMCP 模块待移除，请在模块管理器中撤销移除","SSMCP is marked for removal. Undo removal in the module manager.");
                case "disabled":return a.lang("SSMCP 模块已停用，请启用后重启手机","SSMCP is disabled. Enable the module and restart the phone.");
                case "invalid":return a.lang("SSMCP 模块文件损坏或版本不符，请重新安装模块","SSMCP module files are damaged or versions differ. Reinstall the module.");
                default:return a.lang("模块操作失败，请稍后重试或检查模块日志","Module operation failed. Try again or check the module log.");
            }
        }
    }

    // No relay, editor or intent data is ever interpolated into a root command.
    // Check the installed module on every call, including after permission changes.
    static final String CHECK=
        "export PATH=/system/bin:/system/xbin\n"+
        "[ \"$(id -u)\" = 0 ] || exit 1\n"+
        "m=/data/adb/modules/ssmcp\n"+
        "[ ! -e \"$m/remove\" ] || exit 41\n"+
        "[ ! -e \"$m/disable\" ] || exit 42\n"+
        "[ ! -e \"$m/update\" ] && [ ! -d /data/adb/modules_update/ssmcp ] || exit 43\n"+
        "[ -d \"$m\" ] || exit 44\n"+
        "[ ! -L \"$m\" ] && [ ! -L \"$m/bin\" ] || exit 45\n"+
        "for file in module.prop control.sh state.sh service.sh bin/ssmcp; do\n"+
        "  [ -f \"$m/$file\" ] && [ ! -L \"$m/$file\" ] && [ -r \"$m/$file\" ] || exit 45\n"+
        "done\n"+
        "[ -x \"$m/bin/ssmcp\" ] || exit 45\n"+
        "[ \"$(sed -n 's/^id=//p' \"$m/module.prop\")\" = ssmcp ] || exit 45\n"+
        "version=$(sed -n 's/^version=v\\{0,1\\}//p' \"$m/module.prop\")\n"+
        "case \"$version\" in ''|*[!0-9A-Za-z.+-]*) exit 45;; esac\n"+
        "cli=$(\"$m/bin/ssmcp\" --version) || exit 45\n"+
        "[ \"$cli\" = \"ssmcp $version\" ] || exit 45\n"+
        "ctl() { /system/bin/sh \"$m/control.sh\" \"$1\"; }\n";
    static String command(String op){
        String action;
        switch(op){
            case "status":action="";break;
            case "stop":action="ctl stop >/dev/null || exit 46\n";break;
            case "start":action="ctl start >/dev/null || exit 46\nsleep 1\n";break;
            case "restart":action="ctl stop >/dev/null && ctl start >/dev/null || exit 46\nsleep 1\n";break;
            default:throw new IllegalArgumentException();
        }
        return CHECK+action+"printf '%s\\n' \"$version\"\n"+
                "MODDIR=$m; SSMCP_STATE=/data/adb/ssmcp; . \"$m/state.sh\"\n"+
                "pid=$(live_ssmcp_pid 2>/dev/null) || pid=\n"+
                "printf 'pid=%s\\n' \"$pid\"\nctl status || exit 46\n";
    }

    static Result parse(int code,String output){
        switch(code){
            case 41:return new Result("removed");
            case 42:return new Result("disabled");
            case 43:return new Result("reboot");
            case 44:return new Result("missing");
            case 45:return new Result("invalid");
            case 46:return new Result("error");
            case 0:break;
            default:return new Result("denied");
        }
        int end=output.indexOf('\n');
        if(end<1 || end>80)return new Result("invalid");
        String version=output.substring(0,end);
        if(!version.matches("[0-9]+\\.[0-9]+\\.[0-9]+(?:[-+][A-Za-z0-9.+-]+)?"))return new Result("invalid");
        try{
            String body=output.substring(end+1),pid="";
            if(body.startsWith("pid=")){
                int line=body.indexOf('\n');
                if(line<0)return new Result("invalid");
                pid=body.substring(4,line);
                if(!pid.isEmpty()&&!pid.matches("[1-9][0-9]{0,8}"))return new Result("invalid");
                body=body.substring(line+1);
            }
            JSONObject status=new JSONObject(body);
            Result result=new Result(status.getString("state"),version,pid,TrafficView.valid(status.optJSONObject("traffic")),LocalConnections.read(status));
            if(result.ready())return result;
        }catch(org.json.JSONException ignored){}
        return new Result("invalid");
    }

    static Result run(String op){
        return root(command(op),ModuleControl::parse,Result::new);
    }
    static SudoRequest sudoRequest(String id,String mode){
        return root(SudoRequest.readCommand(id,mode),
                (code,body)->code==0?SudoRequest.parse(id,mode,body):null,error->null);
    }
    static boolean sudoReply(SudoRequest request,boolean approved){
        return root(request.replyCommand(approved),(code,body)->code==0,error->false);
    }

    static final class Raw {
        final int code;
        final String output;
        Raw(int code,String output){this.code=code;this.output=output;}
        boolean ok(){return code==0;}
    }
    // Only called with fixed, local operations. Editor text and APK bytes go via
    // stdin, never through a shell command or intent.
    static Raw config(String action, byte[] input){
        switch(action){
            case "read":case "save":case "tree":case "resource":case "validate":case "share-files":case "get /resources/~1local~1android":break;
            default:throw new IllegalArgumentException("Invalid config action");
        }
        String guard="s=/data/adb/ssmcp\n"+
                "[ -d \"$s\" ] && [ ! -L \"$s\" ] && [ \"$(stat -c %u:%a \"$s\")\" = 0:700 ] || exit 45\n"+
                "[ -f \"$s/config.toml\" ] && [ ! -L \"$s/config.toml\" ] && [ \"$(stat -c %u:%h \"$s/config.toml\")\" = 0:1 ] || exit 45\n"+
                "[ ! -L \"$s/config.toml.lock\" ] && [ ! -L \"$s/config.d\" ] || exit 45\n";
        return raw(CHECK+guard+"exec \"$m/bin/ssmcp\" -F \"$s/config.toml\" config "+action,
                input, 8*1024*1024);
    }
    // Only the plugin management sheet calls this after an explicit local
    // Root/module check. Plugin commands never evaluate shell/intent strings.
    static Raw plugin(String action,String id,byte[] manifest){
        return raw(CHECK+PluginCommand.build(action,id,manifest.length),
                manifest,PluginCommand.OUTPUT_LIMIT);
    }
    // Reuse the module's authenticated local browser Action and validator.
    // Do not duplicate privileged shell-policy editing in the Manager.
    static Raw openRuntimePolicy(){
        return raw(CHECK+"[ -f \"$m/action.sh\" ] && [ ! -L \"$m/action.sh\" ] || exit 45\n"+
                "exec /system/bin/sh \"$m/action.sh\"\n",new byte[0],32768);
    }
    static Raw pluginInstallLocal(String fingerprint,byte[] manifest){
        return raw(CHECK+PluginCommand.installLocal(fingerprint,manifest.length),manifest,PluginCommand.OUTPUT_LIMIT);
    }
    static Raw pluginReviewed(String action,String id,String fingerprint){
        return raw(CHECK+PluginCommand.reviewed(action,id,fingerprint),new byte[0],PluginCommand.OUTPUT_LIMIT);
    }
    static Raw pluginPort(String id,int expected,int port){
        return raw(CHECK+PluginCommand.configurePort(id,expected,port),new byte[0],PluginCommand.OUTPUT_LIMIT);
    }
    static Raw androidResource(){return config("get /resources/~1local~1android",new byte[0]);}
    static Raw raw(String cmd, byte[] input,int limit){
        return root(cmd,input,limit,(code,body)->new Raw(code,body),error->new Raw(-1,error));
    }
    static Raw rawAndroid(String cmd,byte[] input,int limit){
        return root(cmd,input,limit,(code,body)->new Raw(code,body),error->new Raw(-1,error),true);
    }
    private static <T> T root(String cmd,BiFunction<Integer,String,T> parse,Function<String,T> failure){
        return root(cmd,new byte[0],32768,parse,failure);
    }
    private static <T> T root(String cmd,byte[] input,int limit,BiFunction<Integer,String,T> parse,Function<String,T> failure){
        return root(cmd,input,limit,parse,failure,false);
    }
    private static <T> T root(String cmd,byte[] input,int limit,BiFunction<Integer,String,T> parse,Function<String,T> failure,boolean androidRuntime){
        Process p;
        try{
            ProcessBuilder builder=androidRuntime?new ProcessBuilder("su","-p","-c",cmd):new ProcessBuilder("su","-c",cmd);
            if(androidRuntime){
                java.util.Map<String,String> env=builder.environment();
                env.clear();env.put("PATH","/system/bin:/system/xbin");
                env.put("HOME","/data/local/tmp");
                for(String key:new String[]{"ANDROID_ROOT","ANDROID_DATA","ANDROID_ART_ROOT","ANDROID_I18N_ROOT","ANDROID_TZDATA_ROOT",
                    "BOOTCLASSPATH","DEX2OATBOOTCLASSPATH","SYSTEMSERVERCLASSPATH","ANDROID_STORAGE","ANDROID_ASSETS"}){
                    String value=System.getenv(key);
                    if(value!=null && value.startsWith("/"))env.put(key,value);
                }
            }
            p=builder.redirectError(new File("/dev/null")).start();
        }catch(IOException | SecurityException e){return failure.apply("no_su");}
        // Drain while the process runs so a large status document cannot fill the pipe.
        FutureTask<T> read=new FutureTask<>(()->{
            try(OutputStream out=p.getOutputStream()){out.write(input);}
            try(InputStream in=p.getInputStream()){
                ByteArrayOutputStream buf=new ByteArrayOutputStream();
                byte[] block=new byte[1024];
                for(int n;(n=in.read(block))>0;){
                    if(buf.size()+n>limit)return failure.apply("invalid");
                    buf.write(block,0,n);
                }
                return parse.apply(p.waitFor(),buf.toString("UTF-8"));
            }
        });
        new Thread(read,"Module-status").start();
        try{return read.get(40,TimeUnit.SECONDS);}
        catch(TimeoutException e){return failure.apply("timeout");}
        catch(InterruptedException e){Thread.currentThread().interrupt();return failure.apply("error");}
        catch(ExecutionException e){return failure.apply("error");}
        finally{read.cancel(true);if(p.isAlive())p.destroyForcibly();}
    }
}
