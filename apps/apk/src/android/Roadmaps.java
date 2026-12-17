package app.milestones;

import static app.milestones.ReaderPlugin.text;

import app.tauri.plugin.JSObject;
import java.util.function.BooleanSupplier;
import org.json.JSONObject;

final class Roadmaps extends Views {
    Roadmaps(Server server, Session session, String project) {
        super(server, session, project, Server.Route.ROADMAP);
    }

    @Override
    boolean supported(JSONObject item) throws Exception {
        return "roadmap".equals(item.get("layout"));
    }

    @Override
    JSObject settings(JSONObject view, JSObject current) throws Exception {
        for (String key : new String[]{"roadmapStartFieldId", "roadmapEndFieldId"}) {
            current.put(key, view.get(key) == JSONObject.NULL ? JSONObject.NULL : Server.record(text(view, key, 36)));
        }
        return current;
    }

    @Override
    JSObject row(JSONObject item) throws Exception {
        // A null effective date must never fall back to the built-in task date.
        return super.row(item.getJSONObject("task"))
                .put("start", date(item, "start")).put("end", date(item, "end"));
    }

    private static Object date(JSONObject input, String key) throws Exception {
        return input.get(key) == JSONObject.NULL ? JSONObject.NULL : text(input, key, 10);
    }

    JSObject dates(JSONObject args, BooleanSupplier foreground) throws Exception {
        String view = text(args, "view", 36);
        String task = Server.record(text(args, "task", 36));
        String revision = text(args, "revision", 19);
        String taskRevision = text(args, "taskRevision", 19);
        Server.tag(revision);
        Server.tag(taskRevision);
        Object start = date(args, "start");
        Object end = date(args, "end");
        JSObject current = details(server.view(Server.Route.VIEW, session, project, view), view);
        if (!revision.equals(current.get("revision"))) throw new Server.Failure("CONFLICT");
        Object field = current.get("roadmapStartFieldId");
        if (field != JSONObject.NULL && field.equals(current.get("roadmapEndFieldId")) && !start.equals(end))
            throw new Server.Failure("INVALID");
        if (!foreground.getAsBoolean()) throw new Server.Failure("BUSY");
        Server.Reply reply = server.dates(session, project, view, task, revision, taskRevision,
                start == JSONObject.NULL ? null : (String) start, end == JSONObject.NULL ? null : (String) end);
        session.check(server.origin, session.owner);
        reply.checkView(revision);
        JSONObject data = new JSONObject(reply.body).getJSONObject("data");
        String next = text(data, "taskRevision", 19);
        Server.tag(next);
        if (Long.parseLong(next) != Long.parseLong(taskRevision) + 1
                || !start.equals(data.get("start")) || !end.equals(data.get("end")))
            throw new Server.Failure("RESPONSE");
        return new JSObject().put("taskRevision", next).put("start", start).put("end", end);
    }
}
