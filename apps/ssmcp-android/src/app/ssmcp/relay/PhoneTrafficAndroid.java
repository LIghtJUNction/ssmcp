package app.ssmcp.relay;

import android.net.TrafficStats;
import android.os.Process;
import java.util.function.LongSupplier;

/** Public Android API; only the calling Manager UID is queried. */
final class PhoneTrafficAndroid {
    private PhoneTrafficAndroid(){}
    static PhoneTraffic sample(){
        // Read mobile first to minimize non-atomic subtraction discrepancies.
        long mobileTx=read(TrafficStats::getMobileTxBytes),mobileRx=read(TrafficStats::getMobileRxBytes);
        long tx=read(TrafficStats::getTotalTxBytes),rx=read(TrafficStats::getTotalRxBytes);
        int uid=Process.myUid();
        return new PhoneTraffic(tx,rx,mobileTx,mobileRx,
                read(()->TrafficStats.getUidTxBytes(uid)),read(()->TrafficStats.getUidRxBytes(uid)));
    }
    private static long read(LongSupplier f){
        try{return f.getAsLong();}catch(RuntimeException unavailable){return PhoneTraffic.UNKNOWN;}
    }
}
