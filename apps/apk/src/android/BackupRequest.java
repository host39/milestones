package app.milestones;

import static app.milestones.ReaderPlugin.text;

import app.tauri.plugin.JSObject;
import java.util.HashSet;
import org.json.JSONArray;
import org.json.JSONObject;

/** Validate IPC inputs and project only the backup contract fields back to the WebView. */
final class BackupRequest {
    static JSONObject selection(JSONObject args) throws Exception {
        JSONObject source = args.getJSONObject("selection");
        JSONObject body = new JSONObject();
        if (source.has("includeAttachments")) {
            Object value = source.get("includeAttachments");
            if (!(value instanceof Boolean)) throw new Server.Failure("INVALID");
            body.put("includeAttachments", value);
        }
        if (source.has("projectIds")) {
            JSONArray ids = source.getJSONArray("projectIds");
            if (ids.length() == 0 || ids.length() > 100) throw new Server.Failure("INVALID");
            HashSet<String> seen = new HashSet<>();
            for (int i = 0; i < ids.length(); i++) {
                Object id = ids.get(i);
                if (!(id instanceof String) || !seen.add(Server.record((String) id)))
                    throw new Server.Failure("INVALID");
            }
            body.put("projectIds", ids);
        }
        if (body.length() != source.length()) throw new Server.Failure("INVALID");
        return body;
    }

    static String password(JSONObject args) throws Exception {
        if (!args.has("password")) return null;
        String value = text(args, "password", 2048);
        if (value.codePointCount(0, value.length()) > 1024) throw new Server.Failure("INVALID_BACKUP");
        return value;
    }

    private static long number(JSONObject data, String key) throws Exception {
        Object value = data.get(key);
        if (!(value instanceof Integer || value instanceof Long)) throw new Server.Failure("INVALID");
        return ((Number) value).longValue();
    }

    static String token(JSONObject data, String field) throws Exception {
        String token = text(data, field, 64);
        if (!token.matches("[a-f0-9]{64}")) throw new Server.Failure("INVALID_BACKUP");
        return token;
    }

    static JSObject saved(JSONObject data) throws Exception {
        JSObject result = new JSObject();
        if (!data.has("omissions")) return result;
        JSONArray omissions = data.getJSONArray("omissions");
        if (omissions.length() == 0 || omissions.length() > 14) throw new Server.Failure("RESPONSE");
        JSONArray checked = new JSONArray();
        for (int i = 0; i < omissions.length(); i++) {
            Object item = omissions.get(i);
            if (!(item instanceof String) || ((String) item).isEmpty() || ((String) item).length() > 128)
                throw new Server.Failure("RESPONSE");
            checked.put(item);
        }
        return result.put("omissions", checked);
    }

    static JSObject summary(JSONObject data) throws Exception {
        String created = text(data, "createdAt", 40);
        if (number(data, "version") != 1 || !created.matches("[0-9T:.+-]+Z?")) throw new Server.Failure("RESPONSE");
        JSObject result = saved(data).put("version", 1).put("createdAt", created);
        for (String token : new String[]{"replacementToken", "transferToken"}) {
            if (data.has(token)) result.put(token, token(data, token));
        }
        for (String key : new String[]{"projects", "goals", "tasks", "subtasks", "attachments"}) {
            long value = number(data, key);
            if (value < 0 || value > 4294967295L) throw new Server.Failure("RESPONSE");
            result.put(key, value);
        }
        return result;
    }
}
