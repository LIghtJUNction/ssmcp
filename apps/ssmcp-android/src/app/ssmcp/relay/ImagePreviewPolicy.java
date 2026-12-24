package app.ssmcp.relay;

import java.util.Locale;

/** Bounded, local still-image preview. Extension chooses UI only; decoded MIME must match. */
final class ImagePreviewPolicy {
    static final int MAX_BYTES=8*1024*1024;
    private static final int MAX_EDGE=2048, MAX_SOURCE_EDGE=16384;
    private static final long MAX_SOURCE_PIXELS=40_000_000L;

    private ImagePreviewPolicy(){}

    static String mime(String path){
        String name=Directory.basename(path).toLowerCase(Locale.ROOT);
        if(name.endsWith(".png"))return "image/png";
        if(name.endsWith(".jpg")||name.endsWith(".jpeg"))return "image/jpeg";
        if(name.endsWith(".webp"))return "image/webp";
        return "";
    }

    // Reject invalid/mismatched files before full decode. Use powers of two
    // supported by BitmapFactory and ceiling division for odd dimensions.
    static boolean decodedSize(int width,int height){
        return width>0&&height>0&&width<=MAX_EDGE&&height<=MAX_EDGE;
    }

    static int sample(String expectedMime,String detectedMime,int width,int height){
        if(expectedMime.isEmpty()||!expectedMime.equals(detectedMime)||width<=0||height<=0||
                width>MAX_SOURCE_EDGE||height>MAX_SOURCE_EDGE||(long)width*height>MAX_SOURCE_PIXELS)return 0;
        int sample=1;
        while((width+sample-1)/sample>MAX_EDGE||(height+sample-1)/sample>MAX_EDGE)sample*=2;
        return sample;
    }
}
