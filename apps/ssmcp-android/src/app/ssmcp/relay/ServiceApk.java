package app.ssmcp.relay;

import android.content.*;
import android.content.pm.*;
import android.database.*;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import java.io.*;
import java.util.Arrays;

/** The system installer can read only the last verified companion APK. */
public final class ServiceApk extends ContentProvider {
    static final long VERSION_CODE=4;
    static final String PACKAGE="app.ssmcp.publisher",FILE="ssmcp-service.apk";
    static final String TYPE="application/vnd.android.package-archive";
    private static final String URL=UpdatePolicy.ROOT+"download/android-v0.2.4/"+FILE;

    static Uri uri(Context c){return Uri.parse("content://"+c.getPackageName()+".serviceapk/"+FILE);}
    static boolean trusted(Context c,PackageInfo info) {
        if(info==null || !PACKAGE.equals(info.packageName))return false;
        byte[] own=Updates.signer(Updates.installed(c));
        return own!=null && own.length>0 && Arrays.equals(own,Updates.signer(info));
    }
    static synchronized void download(Context c)throws Exception {
        File tmp=File.createTempFile("publisher-",".apk",c.getCacheDir());
        try {
            try(OutputStream out=new FileOutputStream(tmp)){Updates.fetch(URL,UpdatePolicy.MAX_APK,out);}
            PackageInfo info=c.getPackageManager().getPackageArchiveInfo(tmp.getAbsolutePath(),PackageManager.GET_SIGNING_CERTIFICATES);
            if(!trusted(c,info) || info.getLongVersionCode()!=VERSION_CODE)throw new SecurityException();
            if(!tmp.renameTo(new File(c.getCacheDir(),FILE)))throw new IOException();
        }finally{tmp.delete();}
    }
    @Override public boolean onCreate(){return true;}
    @Override public String getType(Uri u){return uri(getContext()).equals(u)?TYPE:null;}
    @Override public ParcelFileDescriptor openFile(Uri u,String mode)throws FileNotFoundException {
        if(!"r".equals(mode) || getType(u)==null)throw new FileNotFoundException();
        return ParcelFileDescriptor.open(new File(getContext().getCacheDir(),FILE),ParcelFileDescriptor.MODE_READ_ONLY);
    }
    @Override public Cursor query(Uri u,String[] projection,String selection,String[] args,String sort){
        if(getType(u)==null)return null;
        String[] keys=projection==null?new String[]{OpenableColumns.DISPLAY_NAME,OpenableColumns.SIZE}:projection;
        MatrixCursor c=new MatrixCursor(keys,1);
        MatrixCursor.RowBuilder row=c.newRow();
        for(String k:keys) {
            if(k.equals(OpenableColumns.DISPLAY_NAME))row.add(FILE);
            else if(k.equals(OpenableColumns.SIZE))row.add(new File(getContext().getCacheDir(),FILE).length());
            else row.add(null);
        }
        return c;
    }
    @Override public Uri insert(Uri u,ContentValues v){throw new UnsupportedOperationException();}
    @Override public int update(Uri u,ContentValues v,String w,String[] a){throw new UnsupportedOperationException();}
    @Override public int delete(Uri u,String w,String[] a){throw new UnsupportedOperationException();}
}
