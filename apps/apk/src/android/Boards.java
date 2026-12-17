package app.milestones;

import static app.milestones.ReaderPlugin.text;

import app.tauri.plugin.JSObject;
import java.util.HashSet;
import java.util.function.BooleanSupplier;
import org.json.JSONArray;
import org.json.JSONObject;

/** Only unfiltered, manually ordered Status Boards have complete lanes on this reader. */
final class Boards {
    private final Server server;
    private final Session session;
    private final String project;

    Boards(Server server, Session session, String project) {
        this.server = server;
        this.session = session;
        this.project = project;
    }

    private JSONArray complete(Server.Reply reply) throws Exception {
        session.check(server.origin, session.owner);
        JSONObject page = new JSONObject(reply.body);
        JSONArray items = page.getJSONArray("items");
        Object total = page.get("total");
        if (!(total instanceof Integer)) throw new Server.Failure("RESPONSE");
        if ((int) total > 100) throw new Server.Failure("LARGE");
        if ((int) total != items.length()) throw new Server.Failure("RESPONSE");
        return items;
    }

    private boolean supported(JSONObject item) throws Exception {
        if (!project.equals(item.get("projectId"))) throw new Server.Failure("RESPONSE");
        return "board".equals(item.get("layout")) && item.get("boardColumnFieldId") == JSONObject.NULL
                && "none".equals(item.get("boardSwimlane")) && "".equals(item.get("filter"))
                && item.getJSONArray("sort").length() == 0;
    }

    private JSObject summary(JSONObject item) throws Exception {
        return new JSObject().put("id", Server.record(text(item, "id", 36))).put("projectId", project)
                .put("title", session.display(text(item, "title", 320)));
    }

    JSObject list() throws Exception {
        JSONArray views = complete(server.board(Server.Route.VIEWS, session, project, null));
        JSONArray boards = new JSONArray();
        HashSet<String> ids = new HashSet<>();
        for (int i = 0; i < views.length(); i++) {
            JSONObject view = views.getJSONObject(i);
            if (!ids.add(Server.record(text(view, "id", 36)))) throw new Server.Failure("RESPONSE");
            if (supported(view)) boards.put(summary(view));
        }
        return new JSObject().put("items", boards);
    }

    private JSObject details(Server.Reply reply, String id) throws Exception {
        session.check(server.origin, session.owner);
        JSONObject view = new JSONObject(reply.body).getJSONObject("data");
        if (!id.equals(view.get("id")) || !supported(view)) throw new Server.Failure("CONFLICT");
        String revision = text(view, "revision", 19);
        reply.check(revision);
        return summary(view).put("revision", revision);
    }

    private JSONArray limits(String view, String revision) throws Exception {
        Server.Reply reply = server.board(Server.Route.LIMITS, session, project, view);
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

    JSObject read(String view) throws Exception {
        JSObject current = details(server.board(Server.Route.VIEW, session, project, view), view);
        String revision = text(current, "revision", 19);
        Server.Reply reply = server.board(Server.Route.CARDS, session, project, view);
        reply.checkCards(revision);
        JSONArray items = complete(reply);
        JSONArray cards = new JSONArray();
        for (int i = 0; i < items.length(); i++) {
            cards.put(ReaderPlugin.row(session, items.getJSONObject(i), project));
        }
        return new JSObject().put("view", current).put("items", cards)
                .put("limits", limits(view, revision));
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
        JSObject current = details(server.board(Server.Route.VIEW, session, project, view), view);
        if (!revision.equals(current.get("revision"))) throw new Server.Failure("CONFLICT");
        if (!foreground.getAsBoolean()) throw new Server.Failure("BUSY");
        JSObject result = details(server.move(session, project, view, task, revision, body), view);
        if (Long.parseLong(text(result, "revision", 19)) <= Long.parseLong(revision))
            throw new Server.Failure("RESPONSE");
        return result;
    }
}
