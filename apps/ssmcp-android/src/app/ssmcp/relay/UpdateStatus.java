package app.ssmcp.relay;

/** Stable persisted installer outcomes, translated only when displayed. */
final class UpdateStatus {
    static final String PENDING = "installer:pending";
    static final String SUCCESS = "installer:success";
    static final String FAILURE = "installer:failure";

    static String display(String state, boolean english, boolean canContinue) {
        switch (state) {
            case PENDING:
            case "等待系统确认，点按继续安装":
            case "系统正在等待安装确认":
            case "Waiting for installation approval":
                if (!canContinue) return english ? "Waiting for installation approval" : "系统正在等待安装确认";
                return english ? "Waiting for Android approval. Tap Continue installation." : "等待系统确认，点按继续安装";
            case SUCCESS:
            case "更新完成":
                return english ? "Update completed" : "更新完成";
            case FAILURE:
            case "安装未完成，可重新尝试":
                return english ? "Installation did not complete. Try again." : "安装未完成，可重新尝试";
            default: return state;
        }
    }
}
