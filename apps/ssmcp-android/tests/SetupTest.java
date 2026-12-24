package app.ssmcp.relay;

/** Pure checks. Never execute su or issue control commands from this test. */
public final class SetupTest {
    private static void check(boolean ok){if(!ok)throw new AssertionError();}
    public static void main(String[] args){
        check(ServiceApk.validCli("0.25.0.1","0.25.0"));
        check(!ServiceApk.validCli("0.25.0.1",""));
        check(!ServiceApk.validCli("0.25.0.1","0.24.1"));
        check(!ServiceApk.validCli("0.25.0.1","0.25"));
        check(!ServiceApk.validCli("0.25.0.1","0.25.0\n"));
        check(!ServiceApk.validCli(null,"0.25.0"));
        for(String state:new String[]{"connected","partial","connecting","stopped","failed"}){
            String output="0.25.0\n{\"state\":\""+state+"\"}\n";
            ModuleControl.Result r=ModuleControl.parse(0,output);
            check(r.ready() && r.version.equals("0.25.0") && r.state.equals(state));
            for(int code:new int[]{1,41,42,43,44,45,46,126,255})
                check(!ModuleControl.parse(code,output).ready());
        }
        String[] errors={"removed","disabled","reboot","missing","invalid","error"};
        for(int i=0;i<errors.length;i++)check(ModuleControl.parse(41+i,"").state.equals(errors[i]));
        for(String bad:new String[]{"", "0.25.0\n{}", "garbage\n{\"state\":\"connected\"}",
                "0.25.0\n{\"state\":\"unknown\"}", "0.25.0\n{broken"})
            check(!ModuleControl.parse(0,bad).ready());
        check(ModuleControl.parse(0,"0.28.1\npid=4321\n{\"state\":\"connected\"}").pid.equals("4321"));
        check(!ModuleControl.parse(0,"0.28.1\npid=invalid\n{\"state\":\"connected\"}").ready());
        check(ModuleControl.parse(0,"0.28.1\npid=4321\n{\"state\":\"connected\"}").traffic==null);
        String partial="0.30.14\npid=4321\n{\"state\":\"partial\",\"connections\":[{\"target\":\"owner@a.example\",\"connected\":true},{\"target\":\"owner@b.example\",\"connected\":false}]}";
        check(ModuleControl.parse(0,partial).connections.online==1);
        check(ModuleControl.parse(1,partial).connections==null);
        check(ModuleControl.parse(0,"0.28.1\n{\"state\":\"connected\"}").connections==null);
        check(TrafficView.bytes(2_500_000_000L).equals("2.50 GB"));
        check(TrafficView.bytes(0).equals("0 B"));
        String status=ModuleControl.command("status");
        check(status.contains("id -u") && status.contains("module.prop") && status.contains("bin/ssmcp"));
        check(!status.contains("ctl start") && !status.contains("ctl stop"));
        try{ModuleControl.command("reset");throw new AssertionError();}
        catch(IllegalArgumentException expected){}
        System.out.println("PASS CLI and module checks, inactive publisher, denied root and pending module states");
    }
}
