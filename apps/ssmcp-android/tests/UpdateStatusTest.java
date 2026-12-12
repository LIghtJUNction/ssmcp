package app.ssmcp.relay;

public final class UpdateStatusTest {
    private static void check(String saved, boolean canContinue, String cn, String en) {
        for (boolean english : new boolean[]{true, false, true}) {
            String actual = UpdateStatus.display(saved, english, canContinue);
            String expected = english ? en : cn;
            if (!expected.equals(actual)) throw new AssertionError(saved + ": expected " + expected + ", got " + actual);
        }
    }

    public static void main(String[] args) {
        // The saved outcome survives a restart, but the Continue button may be gone.
        for (String saved : new String[]{"installer:pending", "等待系统确认，点按继续安装",
                "系统正在等待安装确认", "Waiting for installation approval"}) {
            check(saved, true, "等待系统确认，点按继续安装", "Waiting for Android approval. Tap Continue installation.");
            check(saved, false, "系统正在等待安装确认", "Waiting for installation approval");
        }
        for (String saved : new String[]{"installer:success", "更新完成"})
            check(saved, false, "更新完成", "Update completed");
        for (String saved : new String[]{"installer:failure", "安装未完成，可重新尝试"})
            check(saved, false, "安装未完成，可重新尝试", "Installation did not complete. Try again.");
        check("other status", false, "other status", "other status");
        System.out.println("PASS installer outcomes, available actions, legacy values and English/Chinese switches");
    }
}
