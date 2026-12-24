package app.ssmcp.relay;

public final class PhoneTrafficTest {
    private static void require(boolean ok,String reason){if(!ok)throw new AssertionError(reason);}
    public static void main(String[] args){
        PhoneTraffic t=new PhoneTraffic(900,1500,400,700,100,80);
        require(t.device.total()==2400 && t.mobile.total()==1100 && t.other.total()==1300,"non-overlap per direction");
        require(t.manager.total()==180 && t.device.total()==2400,"UID is not added");
        t=new PhoneTraffic(20,50,30,10,2,3);
        require(t.other.upload==-1 && t.other.download==40 && t.other.total()==-1,"non-atomic inconsistency");
        t=new PhoneTraffic(-1,42,0,-17,-1,0);
        require(t.device.upload==-1 && t.other.upload==-1 && t.other.download==-1 && t.manager.total()==-1,"unsupported never zero");
        t=new PhoneTraffic(Long.MAX_VALUE,1,0,0,0,0);
        require(t.device.total()==-1,"sum overflow unavailable");
        t=new PhoneTraffic(0,0,0,0,0,0);
        require(t.device.total()==0 && t.mobile.total()==0 && t.other.total()==0,"actual boot zero");
        t=new PhoneTraffic(8,12,4,3,0,0);
        require(t.device.total()==20 && t.other.total()==13,"fresh snapshot no pre-boot carry");
        System.out.println("PASS actual network scopes, unknown, mismatch, zero, overflow, reset");
    }
}
