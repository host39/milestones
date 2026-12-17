package app.milestones;

import static app.milestones.ReaderPlugin.text;

import app.tauri.plugin.JSObject;
import java.util.HashSet;
import org.json.JSONArray;
import org.json.JSONObject;

abstract class Views {
    final Server server;
    final Session session;
    final String project;
    private final Server.Route route;

    Views(Server server, Session session, String project, Server.Route route) {
        this.route = route;
        this.server = server;
        this.session = session;
        this.project = project;
    }

    final JSONArray complete(Server.Reply reply) throws Exception {
        session.check(server.origin, session.owner);
        JSONObject page = new JSONObject(reply.body);
        JSONArray items = page.getJSONArray("items");
        Object total = page.get("total");
        if (!(total instanceof Integer)) throw new Server.Failure("RESPONSE");
        if ((int) total > 100) throw new Server.Failure("LARGE");
        if ((int) total != items.length()) throw new Server.Failure("RESPONSE");
        return items;
    }

    abstract boolean supported(JSONObject item) throws Exception;

    private boolean matches(JSONObject item) throws Exception {
        if (!project.equals(item.get("projectId"))) throw new Server.Failure("RESPONSE");
        return supported(item);
    }

    private JSObject summary(JSONObject item) throws Exception {
        return new JSObject().put("id", Server.record(text(item, "id", 36))).put("projectId", project)
                .put("title", session.display(text(item, "title", 320)));
    }

    JSObject list() throws Exception {
        JSONArray views = complete(server.view(Server.Route.VIEWS, session, project, null));
        JSONArray matches = new JSONArray();
        HashSet<String> ids = new HashSet<>();
        for (int i = 0; i < views.length(); i++) {
            JSONObject view = views.getJSONObject(i);
            if (!ids.add(Server.record(text(view, "id", 36)))) throw new Server.Failure("RESPONSE");
            if (matches(view)) matches.put(summary(view));
        }
        return new JSObject().put("items", matches);
    }

    final JSObject details(Server.Reply reply, String id) throws Exception {
        session.check(server.origin, session.owner);
        JSONObject view = new JSONObject(reply.body).getJSONObject("data");
        if (!id.equals(view.get("id")) || !matches(view)) throw new Server.Failure("CONFLICT");
        String revision = text(view, "revision", 19);
        reply.check(revision);
        JSObject current = summary(view).put("revision", revision);
        if (route == Server.Route.ROADMAP) {
            for (String key : new String[]{"roadmapStartFieldId", "roadmapEndFieldId"}) {
                current.put(key, view.get(key) == JSONObject.NULL ? JSONObject.NULL : Server.record(text(view, key, 36)));
            }
        }
        return current;
    }

    JSObject row(JSONObject item) throws Exception {
        return ReaderPlugin.row(session, item, project);
    }

    JSObject read(String view) throws Exception {
        JSObject current = details(server.view(Server.Route.VIEW, session, project, view), view);
        String revision = text(current, "revision", 19);
        Server.Reply reply = server.view(route, session, project, view);
        reply.checkView(revision);
        JSONArray items = complete(reply);
        JSONArray rows = new JSONArray();
        HashSet<String> ids = new HashSet<>();
        for (int i = 0; i < items.length(); i++) {
            JSObject row = row(items.getJSONObject(i));
            if (!ids.add(Server.record(text(row, "id", 36)))) throw new Server.Failure("RESPONSE");
            rows.put(row);
        }
        return new JSObject().put("view", current).put("items", rows);
    }
}
