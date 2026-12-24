package app.ssmcp.relay;

public final class ImagePreviewPolicyTest {
    private static void check(boolean v){if(!v)throw new AssertionError();}
    public static void main(String[] args){
        check(ImagePreviewPolicy.mime("/home/a/毕业.JPG").equals("image/jpeg"));
        check(ImagePreviewPolicy.mime("/mnt/project/Photo.JPEG").equals("image/jpeg"));
        check(ImagePreviewPolicy.mime("/mount/test.png").equals("image/png"));
        check(ImagePreviewPolicy.mime("/mount/photo.WeBp").equals("image/webp"));
        for(String path:new String[]{"/", "/a.png.exe","/a.svg","/a.pdf","/a.gif","/a.jpg?key=1","/png/f"})check(ImagePreviewPolicy.mime(path).isEmpty());
        check(ImagePreviewPolicy.sample("image/png","image/png",1920,1080)==1);
        check(ImagePreviewPolicy.sample("image/png","image/png",2049,1025)==2);
        check(ImagePreviewPolicy.sample("image/jpeg","image/jpeg",8000,4000)==4);
        check(ImagePreviewPolicy.sample("image/webp","image/webp",16384,256)==8);
        for(int value:new int[]{-1,0,16385,Integer.MAX_VALUE})check(ImagePreviewPolicy.sample("image/png","image/png",value,100)==0);
        check(ImagePreviewPolicy.sample("image/png","image/png",10000,10000)==0);
        check(ImagePreviewPolicy.sample("image/jpeg","image/png",100,100)==0);
        check(ImagePreviewPolicy.sample("image/jpeg",null,100,100)==0);
        check(ImagePreviewPolicy.sample("","",100,100)==0);
        check(ImagePreviewPolicy.decodedSize(2048,2048));
        check(!ImagePreviewPolicy.decodedSize(2049,100));
        check(!ImagePreviewPolicy.decodedSize(0,100));
        check(ImagePreviewPolicy.MAX_BYTES==8*1024*1024);
        System.out.println("ImagePreviewPolicyTest passed");
    }
}
