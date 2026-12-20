package app.ssmcp.relay;

import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.Arrays;
import javax.crypto.SecretKeyFactory;
import javax.crypto.spec.PBEKeySpec;

/** Versioned, salted PIN verifier. The plaintext PIN never belongs in preferences. */
final class PinCredential {
    private static final int ITERATIONS=600000, SALT_BYTES=16, HASH_BYTES=32;
    private static final String VERSION="pbkdf2-sha256-v1:";
    private PinCredential(){}
    static boolean valid(char[] pin){
        if(pin==null||pin.length<6||pin.length>12)return false;
        for(char c:pin)if(c<'0'||c>'9')return false;
        return true;
    }
    static String create(char[] pin)throws GeneralSecurityException{
        if(!valid(pin))throw new IllegalArgumentException("PIN must contain 6–12 digits");
        byte[] salt=new byte[SALT_BYTES];new SecureRandom().nextBytes(salt);
        byte[] hash=derive(pin,salt);
        try{return VERSION+hex(salt)+":"+hex(hash);}finally{Arrays.fill(hash,(byte)0);}
    }
    static boolean matches(char[] pin,String record)throws GeneralSecurityException{
        if(!valid(pin)||record==null||!record.startsWith(VERSION))return false;
        String[] fields=record.substring(VERSION.length()).split(":",-1);
        if(fields.length!=2)return false;
        byte[] salt=decode(fields[0],SALT_BYTES),expected=decode(fields[1],HASH_BYTES);
        if(salt==null||expected==null)return false;
        byte[] actual=derive(pin,salt);
        try{return MessageDigest.isEqual(expected,actual);}finally{Arrays.fill(actual,(byte)0);}
    }
    // Five failures trigger a 30-second delay. Repeated failures increase it to 15 minutes.
    static long delayMillis(int failures){
        if(failures<5)return 0L;
        return Math.min(900000L,30000L<<Math.min(failures-5,5));
    }
    private static byte[] derive(char[] pin,byte[] salt)throws GeneralSecurityException{
        PBEKeySpec spec=new PBEKeySpec(pin,salt,ITERATIONS,HASH_BYTES*8);
        try{return SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256").generateSecret(spec).getEncoded();}
        finally{spec.clearPassword();}
    }
    private static String hex(byte[] input){
        StringBuilder b=new StringBuilder(input.length*2);
        for(byte v:input)b.append(Character.forDigit((v>>>4)&15,16)).append(Character.forDigit(v&15,16));
        return b.toString();
    }
    private static byte[] decode(String input,int size){
        if(input.length()!=size*2)return null;
        byte[] bytes=new byte[size];
        for(int i=0;i<size;i++){
            int a=Character.digit(input.charAt(i*2),16),b=Character.digit(input.charAt(i*2+1),16);
            if(a<0||b<0)return null;bytes[i]=(byte)((a<<4)|b);
        }
        return bytes;
    }
}
