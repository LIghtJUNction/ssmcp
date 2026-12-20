package app.ssmcp.relay;

/** Android-independent lock migration and retry-clock decisions. */
final class AppLockPolicy {
    static final String OFF="off",PIN="pin",DEVICE="device",BIOMETRIC="biometric";
    private AppLockPolicy(){}
    static String mode(boolean enabled,String stored){
        // Missing or unknown mode on a previously enabled lock must not become Off.
        if(!enabled)return OFF;
        return PIN.equals(stored)||BIOMETRIC.equals(stored)?stored:DEVICE;
    }
    static long remaining(long wall,long elapsed,int boot,long wallUntil,long elapsedUntil,int storedBoot){
        // A monotonic deadline survives process restarts and wall-clock edits on the same boot.
        long deadline=boot>=0&&boot==storedBoot&&elapsedUntil>0?elapsedUntil:wallUntil;
        long now=boot>=0&&boot==storedBoot&&elapsedUntil>0?elapsed:wall;
        if(deadline<=now)return 0;
        return Math.min(900000L,deadline-now);
    }
    static int nextFailures(int failures){return Math.max(0,Math.min(100,failures))+1;}
}
