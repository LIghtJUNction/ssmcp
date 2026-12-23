    private JSONObject testsGrant(Relay r, String input) throws Exception {
        if(!r.origin.equals("http://127.0.0.1:18777"))throw new java.io.IOException("仅允许本机测试");
        JSONObject g=new JSONObject().put("access_token",input);
        if(r.endpoint.endsWith("/mcp"))
            g.put("management_token",input.equals("demo2")?"fixture-owner2":"fixture-owner").put("ssmcp_management_endpoint",r.origin+"/oauth/mobile");
        return g;
    }
