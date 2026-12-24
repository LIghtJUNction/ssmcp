package app.ssmcp.relay;

import android.graphics.*;
import android.text.*;
import android.view.*;
import android.widget.*;
import java.math.BigDecimal;
import java.util.*;
import org.json.*;
import static app.ssmcp.relay.RelayAccount.action;

/** Separate relay accounting and Android network-layer measurements. Prices stay in integer minor units. */
final class TrafficPanel {
    private final RelayPanel panel;
    private final Main a;
    private final LinearLayout body;
    private final JSONObject traffic;
    private final String period;

    TrafficPanel(RelayPanel panel,JSONObject traffic){
        this.panel=panel;a=panel.a;body=panel.body;
        this.traffic=traffic;period=traffic.optString("period","");
    }

    static String bytes(long n){
        if(n<0)return "—";
        if(n<1000)return n+" B";
        String[] units={"B","KB","MB","GB","TB","PB","EB"};
        double count=n;int i=0;
        while(count>=1000 && i<units.length-1){count/=1000;i++;}
        return String.format(Locale.ROOT,count<10?"%.2f %s":count<100?"%.1f %s":"%.0f %s",count,units[i]);
    }
    static String summary(Main a,JSONObject q){
        if(!q.isNull("remaining_bytes"))return a.lang("剩余 ","Remaining · ")+bytes(q.optLong("remaining_bytes",-1));
        if(!q.isNull("used_bytes"))return a.lang("已用 ","Used · ")+bytes(q.optLong("used_bytes",-1));
        return q.optString("period","");
    }
    private String t(String zh,String en){return panel.t(zh,en);}

    void show(){
        panel.page(t("流量与订单","Traffic & orders"),panel::home,true);
        long used=traffic.optLong("used_bytes",-1),left=traffic.optLong("remaining_bytes",-1);
        if(used>=0){
            a.section(body,(period.isEmpty()?"":period+" · ")+t("中继账号计量","Relay account usage"));
            a.text(body,bytes(used),32,a.ink,true).setTextIsSelectable(true);
            if(left>=0){
                double total=traffic.optLong("limit_bytes",-1);
                if(total<=0)total=(double)used+left;
                double fraction=total>0?Math.min(1,used/total):0;
                a.space(body,12);
                LinearLayout bar=a.add(body,a.line(false));
                bar.setBackground(a.box(a.soft,5));
                View mark=a.put(bar,new View(a),0,a.dp(9),(float)fraction);
                mark.setBackground(a.box(a.blue,5));
                a.put(bar,new Space(a),0,a.dp(9),1-(float)fraction);
                panel.describe(t("剩余 ","Remaining · ")+bytes(left));
            }
        }
        if(!traffic.isNull("uploaded_bytes") || !traffic.isNull("downloaded_bytes")){
            a.space(body,16);
            LinearLayout directions=a.add(body,a.line(false));
            metric(directions,t("上传","Uploaded"),traffic.optLong("uploaded_bytes",-1));
            metric(directions,t("下载","Downloaded"),traffic.optLong("downloaded_bytes",-1));
        }
        if("wallet".equals(traffic.optString("mode")) || "lmm_wallet".equals(traffic.optString("mode")))
            panel.describe(t("按用量从 LMM API 钱包扣费。","Billed to your LMM API wallet by usage."));
        JSONArray history=traffic.optJSONArray("history");
        if(history!=null)chart(history);

        JSONObject offer=traffic.optJSONObject("offer");
        if(offer!=null && valid(offer))panel.button(t("购买流量","Buy traffic"),true,()->purchase(offer));
        showPhoneTraffic(PhoneTrafficAndroid.sample());

        JSONArray orders=traffic.optJSONArray("orders");
        if(orders!=null){
            a.section(body,t("订单记录","Orders"));
            if(orders.length()==0)panel.describe(t("暂无订单","No orders"));
            int end=Math.min(orders.length(),100);
            for(int i=0;i<end;i++){
                JSONObject order=orders.optJSONObject(i);
                if(order==null || order.optString("id","").isEmpty())continue;
                String label=order.optLong("quantity_gb")+" GB";
                String detail=order.optString("period",period)+" · "+state(order);
                a.row(body,"doc",label,detail,a.sub,()->detail(order,label));
            }
            if(end<orders.length())panel.describe(t("仅显示前 100 笔订单","Showing the first 100 orders"));
        }
    }

    // Same page, different measurement domains. Device and Manager counters
    // overlap, and must never be added to relay account/publisher counters.
    void showPhoneTraffic(PhoneTraffic sample){
        a.section(body,t("手机实际收发 · 本次开机","Phone network traffic · Since boot"));
        a.text(body,bytes(sample.device.total()),28,a.ink,true).setTextIsSelectable(true);
        phoneRow(t("整台手机 · 所有网络","Whole phone · All networks"),sample.device);
        phoneRow(t("移动网络","Mobile networks"),sample.mobile);
        phoneRow(t("非移动网络（含 Wi-Fi）","Non-mobile networks (includes Wi-Fi)"),sample.other);
        phoneRow(t("SSMCP Manager 本身","SSMCP Manager UID"),sample.manager);
        panel.describe(t("系统网络层计数，重启后重新累计。非移动网络由两次独立读取的差值估计；可能含其他网络，Wi-Fi 单独用量暂不可得。Manager 属于整机用量的一部分，不含独立发布端或 Root 模块。系统 VPN 等因素可能影响计数。",
                "OS network-layer counters restart at boot. Non-mobile is an estimate from separate reads and may include other networks; Wi-Fi alone is unavailable. Manager is a subset of phone usage, excluding the separate publisher or root module. VPN and OS accounting may affect values."));
        a.section(body,t("SSMCP 本机模块 · UTC 自然月","SSMCP local module · UTC month"));
        panel.describe(t("模块按压缩后的中继二进制传输负载计量，需通过原有本机授权查看。它与账号配额及整机网络层计数不同，不相加。",
                "The module measures compressed relay binary payload. View it through existing local authorization. It is separate from account quota and phone network-layer counters; do not add them."));
        panel.button(t("查看本机模块用量","View local module usage"),false,()->new LocalModuleSheet(a));
        a.section(body,t("流量消耗归因","Traffic attribution"));
        unknownRow(t("副屏画面","Screen previews"));
        unknownRow(t("文件传输","File transfers"));
        unknownRow(t("工具调用","Tool calls"));
        unknownRow(t("心跳与握手","Heartbeats & handshake"));
        panel.describe(t("副屏、文件和工具的请求与响应共用中继通道。目前没有独立字节计量；心跳、握手和传输协议开销也在模块负载统计范围之外。以上分类保留未知，避免重复归因。",
                "Screen, file and tool requests and responses share the relay stream. Their separate bytes are unavailable; heartbeat, handshake and transport overhead are outside the module payload counter. Categories stay unknown to avoid duplicate attribution."));
    }
    private void phoneRow(String title,PhoneTraffic.Counts counts){
        a.space(body,10);
        a.text(body,title,14,a.ink,true);
        a.text(body,t("↑ 上传 ","↑ Sent ")+bytes(counts.upload)+"  ·  "+t("↓ 下载 ","↓ Received ")+bytes(counts.download),13,a.sub,false);
    }
    private void unknownRow(String title){
        a.space(body,8);
        LinearLayout row=a.add(body,a.line(false));
        a.put(row,a.type(title,14,a.ink,false),0,a.wrap,1);
        a.put(row,a.type(t("暂不可得","Unavailable"),13,a.sub,false),a.wrap,a.wrap,0);
    }
    private void metric(LinearLayout row,String title,long amount){
        if(amount<0)return;
        LinearLayout cell=a.put(row,a.line(true),0,a.wrap,1);
        a.text(cell,title,13,a.sub,false);
        a.space(cell,4);a.text(cell,bytes(amount),17,a.ink,true);
    }
    private void chart(JSONArray history){
        ArrayList<JSONObject> samples=new ArrayList<>();
        long peak=0;
        for(int i=Math.max(0,history.length()-12);i<history.length();i++){
            JSONObject value=history.optJSONObject(i);
            if(value==null || value.optString("period","").isEmpty() || value.optLong("used_bytes",-1)<0)continue;
            samples.add(value);peak=Math.max(peak,value.optLong("used_bytes"));
        }
        if(samples.isEmpty())return;
        a.section(body,t("用量记录","Usage history"));
        TextView selected=a.text(body,"",15,a.ink,true);
        selected.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        a.space(body,8);
        LinearLayout series=a.add(body,a.line(false));
        series.setBaselineAligned(false);
        for(JSONObject sample:samples){
            long amount=sample.optLong("used_bytes");
            String date=sample.optString("period");
            String description=date+" · "+bytes(amount);
            LinearLayout cell=a.put(series,a.line(true),0,a.dp(94),1);
            cell.setContentDescription(description);
            a.pad(cell,3,0);
            cell.setGravity(Gravity.BOTTOM);
            int height=amount>0?Math.max(a.dp(3),(int)(a.dp(84)*(amount/(double)peak))):a.dp(1);
            View bar=a.put(cell,new View(a),a.full,height,0);
            bar.setBackground(a.box(a.blue,5));
            a.hit(cell,0,8,()->{
                selected.setText(description);
                for(int k=0;k<series.getChildCount();k++){
                    View item=series.getChildAt(k);
                    item.setSelected(item==cell);item.setAlpha(item==cell?1f:.38f);
                }
            });
        }
        View tail=series.getChildAt(series.getChildCount()-1);
        tail.callOnClick();
        a.space(body,6);
        LinearLayout axis=a.add(body,a.line(false));
        a.put(axis,a.type(samples.get(0).optString("period"),12,a.sub,false),a.wrap,a.wrap,0);
        if(samples.size()>1){
            a.fill(axis);
            a.put(axis,a.type(samples.get(samples.size()-1).optString("period"),12,a.sub,false),a.wrap,a.wrap,0);
        }
    }

    private boolean valid(JSONObject offer){
        long min=offer.optLong("min_gb"),max=offer.optLong("max_gb");
        int decimals=offer.optInt("currency_decimals",-1);
        return min>0 && min<=max && !period.isEmpty() && !offer.optString("nonce","").isEmpty() &&
                decimals>=0 && decimals<=8 && offer.optLong("price_per_gb_minor")>0 &&
                offer.optString("currency","").matches("[A-Za-z]{3}");
    }
    private String price(JSONObject offer,long gb){
        return BigDecimal.valueOf(offer.optLong("price_per_gb_minor"),offer.optInt("currency_decimals"))
                .multiply(BigDecimal.valueOf(gb)).toPlainString()+" "+offer.optString("currency");
    }
    private void purchase(JSONObject offer){
        panel.page(t("购买流量","Buy traffic"),this::show,false);
        long min=offer.optLong("min_gb"),max=offer.optLong("max_gb");
        String unit=price(offer,1)+" / GB";
        String expiry=offer.optString("expiry","");
        String ends=expiry.isEmpty()?t("本月末到期","Expires at month end"):t("到期时间 ","Expires ")+expiry;
        panel.describe(unit+" · "+t("税前","Before tax"));
        panel.describe(ends);
        a.section(body,t("购买数量","Quantity")+" · "+min+" – "+max+" GB");
        EditText qty=a.add(body,a.input("GB"));
        qty.setInputType(InputType.TYPE_CLASS_NUMBER);
        qty.setFilters(new InputFilter[]{new InputFilter.LengthFilter(19)});
        a.space(body,15);
        TextView amount=a.text(body,"",24,a.ink,true);
        qty.addTextChangedListener(new TextWatcher(){
            public void beforeTextChanged(CharSequence s,int start,int count,int after){}
            public void onTextChanged(CharSequence s,int start,int before,int count){}
            public void afterTextChanged(Editable value){
                long n=number(value);
                amount.setText(n>=min && n<=max?price(offer,n):"—");
            }
        });
        qty.setText(Long.toString(min));qty.selectAll();
        panel.button(t("核对订单","Review order"),true,()->{
            long n=number(qty.getText());
            if(n<min || n>max){qty.setError(min+" – "+max+" GB");return;}
            String details=n+" GB  ·  "+price(offer,n)+"\n"+unit+"\n"+ends+"\n\n"+
                    t("创建订单只预留流量。请在收银台确认含税金额并付款。","Ordering reserves traffic. Confirm the final total with tax at checkout.");
            panel.confirm(t("确认订单","Confirm order"),details,t("确认到期时间并下单","Accept expiry and order"),
                    ()->panel.order(action("purchase","quantity",n,"nonce",offer.optString("nonce"),"period",period,"confirmed",true,
                            "price_per_gb_minor",offer.optLong("price_per_gb_minor"),"currency",offer.optString("currency"),
                            "currency_decimals",offer.optInt("currency_decimals"))));
        });
    }
    private long number(Editable value){
        try{return Long.parseLong(value.toString());}
        catch(NumberFormatException e){return -1;}
    }
    private String state(JSONObject order){
        switch(order.optString("state","").toLowerCase(Locale.ROOT)){
            case "pending":case "reserved":return canPay(order)?t("待付款","Pending payment"):t("待核对","Awaiting reconciliation");
            case "granted":return t("已到账","Credited");
            case "paid":return t("已付款","Paid");
            case "paidexpired":case "paid_expired":return t("已付款，流量已过期","Paid, quota expired");
            case "cancelled":case "canceled":return t("已取消","Cancelled");
            default:return order.optString("state","");
        }
    }
    private boolean canPay(JSONObject order){
        String state=order.optString("state","");
        return order.optBoolean("can_checkout",state.equalsIgnoreCase("reserved") || state.equalsIgnoreCase("pending") ||
                state.equals("待付款")) && order.optLong("checkout_deadline",Long.MAX_VALUE)>Relay.now();
    }
    private void detail(JSONObject order,String title){
        panel.page(t("订单详情","Order details"),this::show,false);
        a.space(body,12);a.text(body,title,28,a.ink,true);
        panel.describe(order.optString("period",period)+" · "+state(order));
        int decimals=order.optInt("currency_decimals",-1);
        if(order.optLong("base_minor",-1)>=0 && decimals>=0 && decimals<=8)
            panel.describe(BigDecimal.valueOf(order.optLong("base_minor"),decimals).toPlainString()+" "+order.optString("currency",""));
        a.section(body,t("订单编号","Order number"));
        String id=order.optString("id");
        a.text(body,id,15,a.ink,false).setTextIsSelectable(true);
        if(canPay(order))panel.button(t("前往收银台","Continue to checkout"),true,
                ()->panel.order(action("checkout","id",id)));
    }
}
