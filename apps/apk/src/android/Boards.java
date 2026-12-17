package app.milestones;

import static app.milestones.ReaderPlugin.text;

import app.tauri.plugin.JSObject;
import java.util.function.BooleanSupplier;
import org.json.JSONArray;
import org.json.JSONObject;

/** Only unfiltered, manually ordered Status Boards have complete lanes on this reader. */
final class Boards extends Views {
    Boards(Server server, Session session, String project) {
        super(server, session, project, Server.Route.CARDS);
    }

    @Override
    boolean supported(JSONObject item) throws Exception {
        return "board".equals(item.get("layout")) && item.get("boardColumnFieldId") == JSONObject.NULL
                && "none".equals(item.get("boardSwimlane")) && "".equals(item.get("filter"))
                && item.getJSONArray("sort").length() == 0;
    }

    private JSONArray limits(String view, String revision) throws Exception {
        Server.Reply reply = server.view(Server.Route.LIMITS, session, project, view);
        reply.check(revision);
        JSONArray items = complete(reply);
        JSONArray limits = new JSONArray();
        for (int i = 0; i < items.length(); i++) {
            JSONObject item = items.getJSONObject(i);
            JSONObject lane = item.getJSONObject("lane");
            if (!"status".equals(lane.get("kind")) || !(item.get("maxItems") instanceof Integer)
                    || !(item.get("count") instanceof Integer) || !(item.get("warning") instanceof Boolean))
                throw new Server.Failure("RESPONSE");
            limits.put(new JSONObject().put("lane", new JSONObject().put("kind", "status")
                    .put("status", text(lane, "status", 10))).put("maxItems", item.get("maxItems"))
                    .put("count", item.get("count")).put("warning", item.get("warning")));
        }
        return limits;
    }

    @Override
    JSObject read(String view) throws Exception {
        JSObject result = super.read(view);
        String revision = text(result.getJSONObject("view"), "revision", 19);
        return result.put("limits", limits(view, revision));
    }

    private static String neighbor(JSONObject args, String key) throws Exception {
        return args.get(key) == JSONObject.NULL ? null : text(args, key, 36);
    }

    JSObject move(JSONObject args, BooleanSupplier foreground) throws Exception {
        String view = text(args, "view", 36);
        String task = text(args, "task", 36);
        String revision = text(args, "revision", 19);
        Server.tag(revision);
        String body = Server.position(task, text(args, "taskRevision", 19),
                neighbor(args, "previousId"), neighbor(args, "nextId"),
                args.has("status") ? text(args, "status", 10) : null);
        // The API also accepts other layouts. Check the saved settings under the same If-Match.
        JSObject current = details(server.view(Server.Route.VIEW, session, project, view), view);
        if (!revision.equals(current.get("revision"))) throw new Server.Failure("CONFLICT");
        if (!foreground.getAsBoolean()) throw new Server.Failure("BUSY");
        JSObject result = details(server.move(session, project, view, task, revision, body), view);
        if (Long.parseLong(text(result, "revision", 19)) <= Long.parseLong(revision))
            throw new Server.Failure("RESPONSE");
        return result;
    }
}
