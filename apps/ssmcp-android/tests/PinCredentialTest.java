package app.ssmcp.relay;

public final class PinCredentialTest {
    private static void check(boolean value){if(!value)throw new AssertionError();}
    public static void main(String[] args)throws Exception{
        char[] pin="192837".toCharArray();
        check(PinCredential.valid(pin));
        check(!PinCredential.valid("12345".toCharArray()));
        check(!PinCredential.valid("1234567890123".toCharArray()));
        check(!PinCredential.valid("１２３４５６".toCharArray()));
        check(!PinCredential.valid("abc123".toCharArray()));
        String one=PinCredential.create(pin),two=PinCredential.create(pin);
        check(!one.equals(two));check(one.matches("pbkdf2-sha256-v1:[0-9a-f]{32}:[0-9a-f]{64}"));
        check(PinCredential.matches(pin,one));check(PinCredential.matches(pin,two));
        check(!PinCredential.matches("192838".toCharArray(),one));
        check(!PinCredential.matches(pin,null));check(!PinCredential.matches(pin,"123456"));
        check(!PinCredential.matches(pin,"pbkdf2-sha256-v1:xx:yy"));
        check(!PinCredential.matches(pin,one+":extra"));
        try{PinCredential.create("1234".toCharArray());throw new AssertionError();}catch(IllegalArgumentException expected){}
        check(PinCredential.delayMillis(4)==0);check(PinCredential.delayMillis(5)==30000);
        check(PinCredential.delayMillis(6)==60000);check(PinCredential.delayMillis(100)==900000);
        System.out.println("PinCredentialTest passed");
    }
}
