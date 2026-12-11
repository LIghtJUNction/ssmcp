package app.ssmcp.relay;

public final class UpdateStatusTest {
    public static void main(String[] args) {
        String[] keys = {UpdateStatus.PENDING, UpdateStatus.SUCCESS, UpdateStatus.FAILURE};
        String[] cn = {"等待系统确认，点按继续安装", "更新完成", "安装未完成，可重新尝试"};
        String[] en = {"Waiting for Android approval. Tap Continue installation.", "Update completed", "Installation did not complete. Try again."};
        for (int i = 0; i < keys.length; i++) {
            // Persisted value is unchanged across a fresh display and language switch.
            for (String saved : new String[]{keys[i], cn[i]}) {
                if (!en[i].equals(UpdateStatus.display(saved, true))) throw new AssertionError(saved);
                if (!cn[i].equals(UpdateStatus.display(saved, false))) throw new AssertionError(saved);
                if (!en[i].equals(UpdateStatus.display(saved, true))) throw new AssertionError(saved);
            }
        }
        if (!"other status".equals(UpdateStatus.display("other status", true))) throw new AssertionError();
        System.out.println("PASS installer outcomes in English/Chinese, legacy values and language switches");
    }
}
