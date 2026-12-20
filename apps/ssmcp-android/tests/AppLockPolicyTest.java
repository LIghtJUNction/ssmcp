package app.ssmcp.relay;

public final class AppLockPolicyTest {
    private static void check(boolean condition){if(!condition)throw new AssertionError();}
    public static void main(String[] args){
        check(AppLockPolicy.mode(false,null).equals("off"));
        check(AppLockPolicy.mode(false,"pin").equals("off"));
        check(AppLockPolicy.mode(true,null).equals("device"));
        check(AppLockPolicy.mode(true,"unknown").equals("device"));
        check(AppLockPolicy.mode(true,"pin").equals("pin"));
        check(AppLockPolicy.mode(true,"biometric").equals("biometric"));
        check(AppLockPolicy.remaining(100000,1000,42,130000,31000,42)==30000);
        check(AppLockPolicy.remaining(999999,2000,42,130000,31000,42)==29000);
        check(AppLockPolicy.remaining(1,31000,42,130000,31000,42)==0);
        check(AppLockPolicy.remaining(110000,50,43,130000,31000,42)==20000);
        check(AppLockPolicy.remaining(110000,1000,-1,130000,31000,-1)==20000);
        check(AppLockPolicy.remaining(1,50,43,9999999,31000,42)==900000);
        check(AppLockPolicy.nextFailures(-5)==1);
        check(AppLockPolicy.nextFailures(5)==6);
        check(AppLockPolicy.nextFailures(Integer.MAX_VALUE)==101);
        System.out.println("AppLockPolicyTest passed");
    }
}
