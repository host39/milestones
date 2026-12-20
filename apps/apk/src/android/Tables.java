package app.milestones;

import static app.milestones.ReaderPlugin.text;

import app.tauri.plugin.JSObject;
import java.util.HashSet;
import org.json.JSONArray;
import org.json.JSONObject;

final class Tables extends Views {
    Tables(Server server, Session session, String project) {
        super(server, session, project, Server.Route.TABLE);
    }

    @Override
    boolean supported(JSONObject item) throws Exception {
        return "table".equals(item.get("layout"));
    }

    @Override
    JSObject settings(JSONObject view, JSObject current) throws Exception {
        Object filter = view.get("filter");
        if (!(filter instanceof String) || ((String) filter).length() > 4096
                || ((String) filter).codePointCount(0, ((String) filter).length()) > 2048)
            throw new Server.Failure("RESPONSE");
        JSONArray sort = view.getJSONArray("sort");
        if (sort.length() > 2) throw new Server.Failure("RESPONSE");
        HashSet<String> fields = new HashSet<>();
        JSONArray levels = new JSONArray();
        for (int i = 0; i < sort.length(); i++) {
            JSONObject level = sort.getJSONObject(i);
            String field = text(level, "field", 8);
            String direction = text(level, "direction", 4);
            if (level.length() != 2 || !field.matches("title|status|priority|start|due")
                    || !direction.matches("asc|desc") || !fields.add(field))
                throw new Server.Failure("RESPONSE");
            levels.put(new JSONObject().put("field", field).put("direction", direction));
        }
        return current.put("filter", session.display((String) filter)).put("sort", levels);
    }

    private static String date(JSONObject item, String key) throws Exception {
        String value = item.get(key) == JSONObject.NULL ? null : text(item, key, 10);
        Server.date(value);
        return value;
    }

    private static Object number(JSONObject item, String key, long max, boolean integer) throws Exception {
        Object value = item.get(key);
        if (value == JSONObject.NULL) return value;
        if (!(value instanceof Number)
                || (integer && !(value instanceof Integer || value instanceof Long)))
            throw new Server.Failure("RESPONSE");
        double amount = ((Number) value).doubleValue();
        if (!Double.isFinite(amount) || amount < 0 || amount > max)
            throw new Server.Failure("RESPONSE");
        return value;
    }

    @Override
    JSObject row(JSONObject item) throws Exception {
        JSObject row = super.row(item);
        Server.record(text(row, "id", 36));
        Server.tag(text(row, "revision", 19));
        String title = text(row, "title", 320);
        String status = text(row, "status", 10);
        String priority = text(item, "priority", 6);
        String start = date(item, "start");
        String end = date(item, "end");
        if (title.indexOf('\0') >= 0 || title.codePointCount(0, title.length()) > 160
                || !status.matches("todo|inProgress|done") || !priority.matches("low|medium|high|urgent")
                || (start != null && end != null && start.compareTo(end) > 0))
            throw new Server.Failure("RESPONSE");
        return row.put("projectId", project).put("parentTaskId", JSONObject.NULL)
                .put("start", start == null ? JSONObject.NULL : start)
                .put("priority", priority)
                .put("estimate", number(item, "estimate", 100_000, false))
                .put("trackedMinutes", number(item, "trackedMinutes", 4_294_967_295L, true));
    }

    JSObject read(String view, int offset) throws Exception {
        JSObject current = details(server.view(Server.Route.VIEW, session, project, view), view);
        Server.Reply reply = server.table(session, project, view, offset);
        session.check(server.origin, session.owner);
        reply.checkView(text(current, "revision", 19));
        JSONObject page = new JSONObject(reply.body);
        JSONArray items = page.getJSONArray("items");
        Object total = page.get("total");
        if (!(total instanceof Integer)) throw new Server.Failure("RESPONSE");
        Server.checkTablePage(offset, items.length(), (int) total);
        JSONArray rows = new JSONArray();
        HashSet<String> ids = new HashSet<>();
        for (int i = 0; i < items.length(); i++) {
            JSObject row = row(items.getJSONObject(i));
            if (!ids.add(text(row, "id", 36))) throw new Server.Failure("RESPONSE");
            rows.put(row);
        }
        return new JSObject().put("view", current).put("items", rows).put("total", total);
    }

    JSObject aggregates(String view, String revision, String groupBy) throws Exception {
        Server.Reply reply = server.tableAggregates(session, project, view, revision, groupBy);
        return new JSObject().put("revision", revision).put("data", new JSONObject(reply.body).getJSONObject("data"));
    }

    JSObject iterationProgress(String view, String revision, int offset) throws Exception {
        Server.Reply reply = server.tableIterationProgress(session, project, view, revision, offset);
        JSONObject page = new JSONObject(reply.body);
        JSONArray items = page.getJSONArray("items");
        Object total = page.get("total");
        if (!(total instanceof Integer) || (int) total < 0
                || items.length() != Math.max(0, Math.min(Server.ITERATION_PAGE_SIZE, (int) total - offset)))
            throw new Server.Failure("RESPONSE");
        return new JSObject().put("revision", revision).put("items", items).put("total", total);
    }
}
