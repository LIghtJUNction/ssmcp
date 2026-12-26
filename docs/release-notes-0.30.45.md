# SSMCP v0.30.45

- Fixed `/_users/me` path resolution on multi-account relays so it resolves to the authenticated caller account instead of querying literal owner `"me"`.
- 修复多账号中继上 `/_users/me` 路径解析，将其映射到当前认证账号，避免按字面量用户名 `"me"` 查询导致 `user unavailable or access service unavailable`。
