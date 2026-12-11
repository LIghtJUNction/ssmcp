package app.ssmcp.relay;

import java.io.*;
import java.lang.reflect.*;
import java.net.*;
import java.util.concurrent.*;
import static java.nio.charset.StandardCharsets.UTF_8;

// Runs on a JDK with android.jar on the classpath. No user session or web service.
public final class LoginCallbackTest {
    private static String get(int port, String query, int hostPort) throws Exception {
        try (Socket s = new Socket("127.0.0.1", port)) {
            s.setSoTimeout(2500);
            s.getOutputStream().write(("GET /callback?" + query + " HTTP/1.1\r\nHost: 127.0.0.1:"
                    + hostPort + "\r\n\r\n").getBytes(UTF_8));
            return new String(s.getInputStream().readAllBytes(), UTF_8);
        }
    }
    public static void main(String[] args) throws Exception {
        Method callback = Login.class.getDeclaredMethod("callback", ServerSocket.class, String.class, String.class, boolean.class);
        callback.setAccessible(true);
        for (boolean deny : new boolean[]{false, true}) {
            try (ServerSocket server = new ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))) {
                int port = server.getLocalPort();
                FutureTask<String> result = new FutureTask<>(() -> {
                    try {
                        return ((java.util.Map<?,?>)callback.invoke(null,server,"expected","https://issuer.example",false)).get("code").toString();
                    } catch (InvocationTargetException e) {
                        if (deny && e.getCause() instanceof IOException
                                && e.getCause().getMessage().contains("未批准")) return "denied";
                        throw e;
                    }
                });
                new Thread(result).start();
                String valid = "state=expected&code=synthetic";
                if (!get(port,valid,port+1).isEmpty()) throw new AssertionError("authority");
                for (String bad : new String[]{"state=expected","code=unknown","state=wrong&code=wrong",
                        valid+"&state=expected",valid+"&iss=https://wrong.example",
                        valid+"&ssmcp_pending=bad","state=expected&ssmcp_pending="+"x".repeat(43)
                                +"&iss=https://issuer.example&user_code=ABCD-EFGH"}) {
                    if (!get(port,bad,port).isEmpty() || result.isDone()) throw new AssertionError(bad);
                }
                String reply=get(port,deny?"state=expected&error=access_denied":valid,port);
                if (!reply.contains("Cache-Control: no-store") || !reply.contains("Referrer-Policy: no-referrer")
                        || reply.contains("expected") || reply.contains("synthetic")) throw new AssertionError("reply");
                if (!(deny?"denied":"synthetic").equals(result.get(3,TimeUnit.SECONDS))) throw new AssertionError("result");
            }
        }
        try (ServerSocket server = new ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))) {
            int port = server.getLocalPort();
            FutureTask<Object> task = new FutureTask<>(() ->
                    callback.invoke(null,server,"expected","https://issuer.example",true));
            new Thread(task).start();
            String receipt = "r".repeat(43);
            String query = "state=expected&iss=https://issuer.example&ssmcp_pending=" + receipt
                    + "&user_code=ABCD-EFGH";
            for (String bad : new String[]{query+"&code=conflict",query+"%0d%0aOther",query+"&error=no",
                    query.replace("expected","stale"),query.replace("&iss=https://issuer.example","")}) {
                if (!get(port,bad,port).isEmpty() || task.isDone()) throw new AssertionError("invalid handoff");
            }
            String response = get(port,query,port);
            if (!response.startsWith("HTTP/1.1 303 ") || response.contains(receipt) || response.contains("expected")
                    || !response.contains("Location: https://github.com/login/device?user_code=ABCD-EFGH\r\n"))
                throw new AssertionError("GitHub handoff");
            if (!receipt.equals(((java.util.Map<?,?>)task.get(3,TimeUnit.SECONDS)).get("ssmcp_pending")))
                throw new AssertionError("missing receipt");
        }
        System.out.println("Login callbacks passed, including denial, malformed input and GitHub handoff.");
    }
}
