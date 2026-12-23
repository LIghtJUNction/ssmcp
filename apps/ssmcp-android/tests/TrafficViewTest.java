package app.ssmcp.relay;
import org.json.JSONObject;
public final class TrafficViewTest {
    private static void check(boolean ok){if(!ok)throw new AssertionError();}
    public static void main(String[] args)throws Exception{
        check(TrafficView.valid(null)==null);
        JSONObject data=new JSONObject("{\"version\":1,\"scope\":\"publisher_relay_ws_binary_payload\",\"timezone\":\"UTC\",\"month\":\"2026-12\",\"first_seen\":1798000000,\"updated_at\":1798000030,\"total\":{\"upload\":2500000000,\"download\":12},\"relays\":{\"a@relay\":{\"upload\":2500000000,\"download\":0},\"b@relay\":{\"upload\":0,\"download\":12}}}");
        check(TrafficView.valid(data)==data);
        check(TrafficView.combined(data.getJSONObject("total")).equals("2.50 GB"));
        check(TrafficView.direction(data.getJSONObject("total"),"上传","下载").equals("↑ 上传 2.50 GB  ·  ↓ 下载 12 B"));
        check(TrafficView.direction(data.getJSONObject("total"),"Up","Down").equals("↑ Up 2.50 GB  ·  ↓ Down 12 B"));
        check(TrafficView.date(1798761599L).equals("2026-12-31 23:59"));
        data.getJSONObject("total").put("download",13);check(TrafficView.valid(data)==null);
        data.getJSONObject("total").put("download",12);data.put("timezone","local");check(TrafficView.valid(data)==null);
        data.put("timezone","UTC");data.getJSONObject("relays").getJSONObject("a@relay").put("upload",-1);check(TrafficView.valid(data)==null);
        check(TrafficView.bytes(0).equals("0 B"));
        System.out.println("PASS traffic scope, multi-account totals, localized directions, UTC and unavailable/invalid values");
    }
}
