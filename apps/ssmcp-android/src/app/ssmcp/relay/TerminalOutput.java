package app.ssmcp.relay;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Display only. File, device and approval APIs still get the original tool result. */
final class TerminalOutput {
    static final String FORMAT = "ssmcp.dev/terminal";

    private TerminalOutput() {}

    static String render(JSONObject result, String command) {
        JSONObject data = result.optJSONObject("structuredContent");
        if (data != null && data.has("exitCode") && data.opt("stdout") instanceof String) {
            return process(data);
        }
        String text = content(result.optJSONArray("content"));
        if (result.optBoolean("isError")) {
            if (!text.isEmpty()) return text;
            if (data == null) return "";
            return data.optString("message", data.optString("error_code", ""));
        }

        // Never interpret a file's contents or a user's stdout as a directory.
        String verb = command.trim().split("\\s+", 2)[0];
        if (data == null && (verb.equals("ls") || verb.equals("stat") || verb.equals("pwd")
                || verb.equals("cd") || verb.equals("chroot")) && text.startsWith("{") && text.trim().endsWith("}")) {
            try { data = new JSONObject(text); } catch (JSONException ignored) {}
        }
        if (data == null) return text;
        String formatted = filesystem(verb, data);
        if (formatted != null) return formatted;
        return text.isEmpty() ? data.toString() : text;
    }

    private static String filesystem(String verb, JSONObject data) {
        switch (verb) {
            case "ls":
                JSONArray items = data.optJSONArray("entries");
                if (items == null) return "file".equals(data.optString("kind")) ? name(data) : null;
                StringBuilder lines = new StringBuilder();
                for (int i = 0; i < items.length(); i++) {
                    String item = name(items.optJSONObject(i));
                    if (item == null) return null;
                    if (i > 0) lines.append('\n');
                    lines.append(item);
                }
                return lines.toString();
            case "pwd":
            case "cd":
            case "chroot":
                if (data.opt("cwd") instanceof String) return escape(data.optString("cwd"));
                break;
            case "stat":
                if (data.opt("path") instanceof String && data.has("kind")) {
                    return data.optString("mode", "-") + "  " + data.optString("kind") + "  "
                            + (data.isNull("size") ? "-" : data.optString("size")) + "  " + escape(data.optString("path"));
                }
                break;
            case "read":
                if (data.opt("text") instanceof String) return data.optString("text");
                if (data.opt("base64") instanceof String) return data.optString("base64");
                break;
            case "write":
            case "create":
            case "append":
            case "edit":
                if (data.opt("path") instanceof String && data.optString("status").matches("written|created|appended|edited"))
                    return data.optString("status") + " " + escape(data.optString("path"));
                break;
        }
        return null;
    }

    private static String name(JSONObject item) {
        if (item == null) return null;
        String value = item.opt("name") instanceof String ? item.optString("name") : "";
        if (value.isEmpty() && item.opt("path") instanceof String) {
            String path = item.optString("path");
            value = path.substring(path.lastIndexOf('/') + 1);
        }
        if (value.isEmpty()) return null;
        return escape(value) + ("directory".equals(item.optString("kind")) ? "/" : "");
    }

    // A name containing a newline must still occupy one display row.
    private static String escape(String value) {
        return value.replace("\\", "\\\\").replace("\r", "\\r").replace("\n", "\\n").replace("\t", "\\t")
                .replace("\u2028", "\\u2028").replace("\u2029", "\\u2029");
    }

    private static String process(JSONObject data) {
        StringBuilder out = new StringBuilder(data.optString("stdout"));
        if (data.opt("stderr") instanceof String) add(out, data.optString("stderr"));
        if (!"0".equals(data.optString("exitCode"))) add(out, "[exit " + data.optString("exitCode", "?") + "]");
        return out.toString();
    }

    private static String content(JSONArray parts) {
        StringBuilder out = new StringBuilder();
        if (parts != null) for (int i = 0; i < parts.length(); i++) {
            JSONObject part = parts.optJSONObject(i);
            if (part != null && "text".equals(part.optString("type"))) add(out, part.optString("text", ""));
        }
        return out.toString();
    }

    private static void add(StringBuilder out, String line) {
        if (line.isEmpty()) return;
        if (out.length() > 0 && out.charAt(out.length() - 1) != '\n') out.append('\n');
        out.append(line);
    }
}
