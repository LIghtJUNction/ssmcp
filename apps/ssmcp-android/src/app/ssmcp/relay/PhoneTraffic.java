package app.ssmcp.relay;

/** Android network-layer counters are a separate since-boot scope. No accounting,
 * telemetry upload, persistence, or cross-UID lookup is performed here. */
final class PhoneTraffic {
    static final long UNKNOWN=-1;
    static final class Counts {
        final long upload,download;
        Counts(long up,long down){upload=known(up);download=known(down);}
        long total(){
            if(upload<0 || download<0)return UNKNOWN;
            try{return Math.addExact(upload,download);}catch(ArithmeticException e){return UNKNOWN;}
        }
    }
    final Counts device,mobile,other,manager;
    PhoneTraffic(long tx,long rx,long mobileTx,long mobileRx,long uidTx,long uidRx){
        device=new Counts(tx,rx);
        mobile=new Counts(mobileTx,mobileRx);
        other=new Counts(remainder(tx,mobileTx),remainder(rx,mobileRx));
        manager=new Counts(uidTx,uidRx);
    }
    private static long known(long value){return value<0?UNKNOWN:value;}
    // Separate reads are not an atomic OS sample. A discrepancy remains unknown.
    private static long remainder(long all,long part){return all<0 || part<0 || part>all?UNKNOWN:all-part;}
}
