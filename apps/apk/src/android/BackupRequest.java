package app.milestones;

import static app.milestones.ReaderPlugin.text;

import app.tauri.plugin.JSObject;
import java.util.HashSet;
import org.json.JSONArray;
import org.json.JSONObject;

/** Validate IPC inputs and project only the backup contract fields back to the WebView. */
final class BackupRequest {
    static String selection(JSONObject args) throws Exception {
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
        return body.toString();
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

    static int size(JSONObject args) throws Exception {
        return Backup.size(Math.toIntExact(number(args, "sizeBytes")));
    }

    static JSObject job(Backup backup, String id, String selection) throws Exception {
        JSONObject data = new JSONObject(backup.job(id, selection)).getJSONObject("data");
        return status(data, id);
    }

    static JSObject current(Backup backup) throws Exception {
        JSONObject response = new JSONObject(backup.current());
        Object data = response.get("data");
        if (data == JSONObject.NULL) return new JSObject().put("data", JSONObject.NULL);
        return new JSObject().put("data", status(response.getJSONObject("data"), null));
    }

    private static JSObject status(JSONObject data, String id) throws Exception {
        String actual = Server.record(text(data, "id", 36));
        String status = text(data, "status", 7);
        String requested = text(data, "requestedAt", 20);
        Object attachments = data.get("includeAttachments");
        Object projects = data.get("selectedProjects");
        if ((id != null && !id.equals(actual)) || !status.matches("queued|running|ready|failed")
                || "ready".equals(status) == data.isNull("sizeBytes")
                || !requested.matches("[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z")
                || !(attachments instanceof Boolean)) throw new Server.Failure("RESPONSE");
        if (projects != JSONObject.NULL) {
            long count = number(data, "selectedProjects");
            if (count < 1 || count > 100) throw new Server.Failure("RESPONSE");
        }
        return new JSObject().put("id", actual).put("status", status)
                .put("sizeBytes", "ready".equals(status) ? size(data) : JSONObject.NULL)
                .put("requestedAt", requested).put("selectedProjects", projects)
                .put("includeAttachments", attachments);
    }

    static String replacementToken(JSONObject data) throws Exception {
        String token = text(data, "replacementToken", 64);
        if (!token.matches("[a-f0-9]{64}")) throw new Server.Failure("INVALID_BACKUP");
        return token;
    }

    static JSObject summary(String body) throws Exception {
        JSONObject data = new JSONObject(body).getJSONObject("data");
        String created = text(data, "createdAt", 40);
        if (number(data, "version") != 1 || !created.matches("[0-9T:.+-]+Z?")) throw new Server.Failure("RESPONSE");
        JSObject result = new JSObject().put("version", 1).put("createdAt", created);
        if (data.has("replacementToken")) result.put("replacementToken", replacementToken(data));
        for (String key : new String[]{"projects", "goals", "tasks", "subtasks", "attachments"}) {
            long value = number(data, key);
            if (value < 0 || value > 4294967295L) throw new Server.Failure("RESPONSE");
            result.put(key, value);
        }
        return result;
    }
}
