package app.milestones;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.URL;
import java.net.URLStreamHandler;
import java.nio.charset.StandardCharsets;
import java.security.cert.Certificate;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicBoolean;
import javax.net.ssl.HttpsURLConnection;

/** Plain JVM checks. A fake URL handler ensures the real request code never reaches a network. */
public final class ReaderTest {
    private static final String ORIGIN = "https://planner.example.com:8443";
    private static final String OWNER = UUID.randomUUID().toString();
    private static final String TOKEN = "0123456789abcdefghijklmnopqrstuvwxyz-A_Z123";
    private static int status = 200;
    private static String owner = OWNER;
    private static String location;
    private static Fake connection;
    private static String body = "{}";
    private static String type = "application/json";

    private static final class Fake extends HttpsURLConnection {
        final ByteArrayOutputStream output = new ByteArrayOutputStream();
        Fake(URL url) { super(url); }
        // Capture the Android method without relying on the desktop JDK's method allowlist.
        public void setRequestMethod(String value) { method = value; }
        public OutputStream getOutputStream() { return output; }
        boolean complete() {
            return (fixedContentLengthLong >= 0 ? fixedContentLengthLong : fixedContentLength) == output.size();
        }
        public void connect() {}
        public void disconnect() {}
        public boolean usingProxy() { return false; }
        public String getCipherSuite() { throw new AssertionError(); }
        public Certificate[] getLocalCertificates() { throw new AssertionError(); }
        public Certificate[] getServerCertificates() { throw new AssertionError(); }
        public InputStream getErrorStream() {
            return status < 400 ? null : new ByteArrayInputStream(body.getBytes(java.nio.charset.StandardCharsets.UTF_8));
        }
        public String getHeaderField(String key) {
            if (key.equals("ETag")) return "\"9007199254740994\"";
            if (key.equals("X-View-Revision")) return "9007199254740994";
            if (key.equals("Location")) return location;
            assert key.equals("X-Milestones-Owner");
            return owner;
        }
        public InputStream getInputStream() {
            assert status == 200 || status == 201 || status == 202;
            return new ByteArrayInputStream(body.getBytes(java.nio.charset.StandardCharsets.UTF_8));
        }
        public String getContentType() { return type; }
        public int getResponseCode() { return status; }
    }

    private interface Attempt { void run() throws Exception; }

    private static void rejects(Attempt action) throws Exception {
        try {
            action.run();
            throw new AssertionError("accepted invalid request");
        } catch (Server.Failure | IllegalArgumentException expected) {
            assert !expected.toString().contains(TOKEN);
        }
    }

    private static void sessionRenewal(Server server) throws Exception {
        Session expired = new Session(ORIGIN, OWNER, 1, TOKEN);
        rejects(() -> server.request(Server.Route.ME, expired, null, null, 0));
        rejects(() -> new Server("https://other.example.com").sessionStatus(expired));
        assert server.sessionStatus(expired).equals("{}");
        assert connection.getURL().toString().equals(ORIGIN + "/api/auth/sessions");
        assert connection.getRequestMethod().equals("GET");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert !connection.getInstanceFollowRedirects() && !connection.getUseCaches();
        status = 401;
        rejects(() -> server.sessionStatus(expired));
        status = 200;
        rejects(() -> expired.renewed(1));
        Session renewed = expired.renewed(Long.MAX_VALUE);
        renewed.check(ORIGIN, OWNER);
        assert renewed.token.equals(TOKEN);

        status = 204;
        assert server.request(Server.Route.LOGOUT, renewed, "{}", null, 0).isEmpty();
        assert connection.getURL().toString().equals(ORIGIN + "/api/auth/logout");
        assert connection.getRequestMethod().equals("POST");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert !connection.getInstanceFollowRedirects();
        status = 200;
    }

    private static void missingVault(Server server, Session session) throws Exception {
        status = 404;
        try {
            server.request(Server.Route.VAULT, session, null, null, 0);
            throw new AssertionError("an absent vault should not be opened");
        } catch (Server.Failure absent) {
            assert absent.code.equals("VAULT_MISSING");
        } finally {
            status = 200;
        }
    }

    private static void sessionRequests(Server server, Session session) throws Exception {
        // An encrypted device must still reach RSAuth for all three operations.
        Session locked = session.with(Server.LOCKED);
        String path = ORIGIN + "/api/auth/sessions";
        assert server.request(Server.Route.SESSIONS, locked, null, null, 0).equals("{}");
        assert connection.getURL().toString().equals(path);
        assert connection.getRequestMethod().equals("GET");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        String current = UUID.randomUUID().toString();
        String other = UUID.randomUUID().toString();
        Fake previous = connection;
        rejects(() -> server.endSession(locked, current, current));
        rejects(() -> server.endSession(locked, current, "../logout"));
        assert connection == previous;

        status = 204;
        server.endSession(locked, current, other);
        assert connection.getURL().toString().equals(path + "/" + other);
        assert connection.getRequestMethod().equals("DELETE");
        assert connection.output.size() == 0;
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert !connection.getInstanceFollowRedirects();
        assert server.request(Server.Route.END_OTHER_SESSIONS, locked, "{}", null, 0).isEmpty();
        assert connection.getURL().toString().equals(path + "/revoke-others");
        assert connection.getRequestMethod().equals("POST");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        status = 200;
    }

    private static void passwordRequests(Server server, Session session) throws Exception {
        String path = ORIGIN + "/api/v1/account/password";
        Session locked = session.with(Server.LOCKED);
        rejects(() -> server.request(Server.Route.PASSWORD_START, null, "{}", null, 0));
        assert server.request(Server.Route.PASSWORD_START, locked, "{}", null, 0).equals("{}");
        assert connection.getURL().toString().equals(path + "/start");
        assert connection.getRequestMethod().equals("POST");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert connection.getRequestProperty("X-Milestones-Owner").equals(OWNER);
        status = 401;
        body = "{\"code\":\"STEP_UP_REQUIRED\"}";
        try {
            server.request(Server.Route.PASSWORD_START, locked, "{}", null, 0);
            throw new AssertionError("MFA was bypassed");
        } catch (Server.Failure expected) {
            assert expected.code.equals("STEP_UP_REQUIRED");
        }
        status = 200;
        body = "{}";
        assert server.request(Server.Route.PASSWORD_FINISH, locked, "{}", null, 0).equals("{}");
        assert connection.getURL().toString().equals(path + "/finish");
        assert connection.getRequestProperty("X-Milestones-Owner").equals(OWNER);
    }

    private static void taskRequests(Server server, Session session, String project) throws Exception {
        String task = UUID.randomUUID().toString();
        String path = ORIGIN + "/api/v1/projects/" + project + "/tasks/" + task;
        String revision = "9007199254740993";
        String patch = "{\"status\":\"done\"}";
        rejects(() -> server.task(null, project, task, revision, patch));
        rejects(() -> server.task(session, "../login", task, revision, patch));
        rejects(() -> server.task(session, project, task + "/subtasks", revision, patch));
        rejects(() -> server.task(session, project, task, null, patch));
        rejects(() -> server.task(session, project, task, revision, null));
        rejects(() -> server.task(session, project, task, revision, "x".repeat(64 * 1024 + 1)));
        rejects(() -> server.request(Server.Route.TASK, session, null, project, 0));
        for (String invalid : new String[]{"", "0", "01", "-1", "*", "1\r\nHeader",
                "\"1\"", "9223372036854775808"}) {
            rejects(() -> server.task(session, project, task, invalid, patch));
        }
        assert Server.tag("9223372036854775807").equals("\"9223372036854775807\"");
        server.task(session, project, task, null, null);
        assert connection.getURL().toString().equals(path);
        assert connection.getRequestMethod().equals("GET");
        assert connection.getRequestProperty("If-Match") == null;
        assert connection.output.size() == 0;
        for (String value : new String[]{"todo", "inProgress", "done"}) {
            String change = "{\"status\":\"" + value + "\"}";
            Server.Reply reply = server.task(session, project, task, revision, change);
            reply.check("9007199254740994");
            rejects(() -> reply.check(revision));
            assert connection.getURL().toString().equals(path);
            assert !connection.getInstanceFollowRedirects() && !connection.getUseCaches();
            assert connection.getRequestMethod().equals("PATCH");
            assert connection.getRequestProperty("If-Match").equals("\"9007199254740993\"");
            assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
            assert connection.getRequestProperty("Content-Type").equals("application/json");
            assert connection.output.toString("UTF-8").equals(change);
        }
        String details = "{\"title\":\"Book tickets\",\"description\":\"\",\"priority\":\"urgent\",\"status\":\"done\"}";
        server.task(session, project, task, revision, details);
        assert connection.getRequestProperty("If-Match").equals("\"9007199254740993\"");
        assert connection.output.toString("UTF-8").equals(details);
        rejects(() -> new Server.Reply("{}", null, null).check(revision));
        rejects(() -> new Server.Reply("{}", "W/" + Server.tag(revision), null).check(revision));
        for (int failure : new int[]{409, 412}) {
            status = failure;
            try {
                server.task(session, project, task, revision, patch);
                throw new AssertionError("accepted stale status");
            } catch (Server.Failure conflict) {
                assert conflict.code.equals("CONFLICT");
            }
        }
        status = 200;
    }

    private static void planning(Server server, Session session, String project) throws Exception {
        final String projects = ORIGIN + "/api/v1/projects";
        server.page(Server.Route.GOALS, session, null, 100, false);
        assert connection.getURL().toString().equals(ORIGIN + "/api/v1/goals?limit=100&offset=100");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        owner = project;
        rejects(() -> server.page(Server.Route.GOALS, session, null, 0, false));
        rejects(() -> server.page(Server.Route.PROJECTS, session, null, 0, false));
        rejects(() -> server.page(Server.Route.PROJECTS, session, null, 0, true));
        owner = OWNER;
        rejects(() -> server.page(Server.Route.GOALS, session, null, 0, true));
        rejects(() -> server.page(Server.Route.TASKS, session, project, 0, true));
        server.page(Server.Route.PROJECTS, session, null, 100, true);
        assert connection.getURL().toString().equals(projects + "?limit=100&offset=100&archived=true");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        server.page(Server.Route.PROJECTS, session, null, 0, false);
        assert connection.getURL().toString().equals(projects + "?limit=100&offset=0");
        server.page(Server.Route.PROGRESS, session, null, 0, false);
        assert connection.getURL().toString().equals(ORIGIN + "/api/v1/planning/progress?limit=100&offset=0");
        server.page(Server.Route.OPEN_TASKS, session, null, 20, false);
        assert connection.getURL().toString().equals(ORIGIN + "/api/v1/planning/open-tasks?limit=20&offset=20");
        rejects(() -> server.page(Server.Route.SEARCH, session, null, 0, false));
        String first = "01994860-38b2-7123-8316-78234be12231";
        String second = "01994860-38b2-7123-8316-78234be12232";
        server.selectedTasks(session, Arrays.asList(first, second), 20);
        assert connection.getURL().toString().equals(ORIGIN + "/api/v1/planning/tasks?projectIds="
                + first + "," + second + "&limit=20&offset=20");
        assert connection.getRequestMethod().equals("GET");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        rejects(() -> server.selectedTasks(session, Collections.emptyList(), 0));
        rejects(() -> server.selectedTasks(session, Collections.nCopies(51, first), 0));
        rejects(() -> server.selectedTasks(session, Arrays.asList(first + "&limit=1"), 0));
        rejects(() -> server.selectedTasks(session, Arrays.asList(first), -20));
        rejects(() -> server.selectedTasks(null, Arrays.asList(first), 0));
        server.search(session, "caf\u00e9 & limit=1#", 15);
        assert connection.getURL().toString().equals(ORIGIN
                + "/api/v1/search?q=caf%C3%A9+%26+limit%3D1%23&limit=15&offset=15");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        rejects(() -> server.search(null, "trip", 0));
        rejects(() -> server.search(session, "trip", -15));
        status = 400;
        try {
            server.search(session, "!", 0);
            throw new AssertionError("accepted an invalid search");
        } catch (Server.Failure invalid) {
            assert invalid.code.equals("QUERY");
        }
        status = 200;
        Server.Reply parent = server.project(session, project);
        parent.check("9007199254740994");
        assert connection.getURL().toString().equals(projects + "/" + project);
        assert connection.getRequestMethod().equals("GET");
        assert connection.getRequestProperty("If-Match") == null;
        String historyProject = "01994860-38b2-7123-8316-78234be12231";
        server.request(Server.Route.PROJECT_PROGRESS, session, null, historyProject, 0);
        assert connection.getURL().toString().equals(projects + "/" + historyProject + "/progress-history");
        assert connection.getRequestMethod().equals("GET");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        rejects(() -> server.request(Server.Route.PROJECT_PROGRESS, session, null, "../other", 0));
        rejects(() -> server.request(Server.Route.PROJECT_PROGRESS, null, null, historyProject, 0));
        String input = "{\"title\":\"New task\"}";
        rejects(() -> server.create(session, project, input, "*"));
        rejects(() -> server.create(session, "../other", input, "1"));
        rejects(() -> server.create(session, project, input, "1"));
        status = 201;
        String task = UUID.randomUUID().toString();
        location = "/api/v1/projects/" + project + "/tasks/" + task;
        Server.Reply created = server.create(session, project, input, "9007199254740993");
        created.checkCreated(project, task, "9007199254740994");
        rejects(() -> created.checkCreated(project, task, "invalid"));
        rejects(() -> created.checkCreated(task, project, "9007199254740994"));
        location = null;
        assert connection.getURL().toString().equals(projects + "/" + project + "/tasks");
        assert connection.getRequestMethod().equals("POST");
        assert connection.getRequestProperty("If-Match").equals("\"9007199254740993\"");
        assert connection.output.toString("UTF-8").equals(input);
        status = 412;
        rejects(() -> server.create(session, project, input, "1"));
        status = 200;
    }

    private static void editEntries(Server server, Session session) throws Exception {
        String id = "01994860-38b2-7123-8316-78234be12231";
        String revision = "9007199254740993";
        String patch = "{\"title\":\"Plan travel\",\"description\":\"\"}";
        for (Server.Route route : new Server.Route[]{Server.Route.GOAL, Server.Route.PROJECT}) {
            String path = ORIGIN + (route == Server.Route.GOAL ? "/api/v1/goals/" : "/api/v1/projects/") + id;
            rejects(() -> server.entry(route, null, id, revision, patch));
            rejects(() -> server.entry(route, session, "../tasks", revision, patch));
            rejects(() -> server.entry(route, session, id, revision, null));
            rejects(() -> server.entry(route, session, id, null, patch));
            rejects(() -> server.entry(route, session, id, "*", patch));
            server.entry(route, session, id, null, null).check("9007199254740994");
            assert connection.getURL().toString().equals(path);
            assert connection.getRequestMethod().equals("GET");
            assert connection.getRequestProperty("If-Match") == null;
            assert connection.output.size() == 0;
            Server.Reply reply = server.entry(route, session, id, revision, patch);
            reply.check("9007199254740994");
            rejects(() -> reply.check(revision));
            assert connection.getURL().toString().equals(path);
            assert !connection.getInstanceFollowRedirects();
            assert connection.getRequestMethod().equals("PATCH");
            assert connection.getRequestProperty("If-Match").equals(Server.tag(revision));
            assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
            assert connection.output.toString("UTF-8").equals(patch);
            status = 412;
            try {
                server.entry(route, session, id, revision, patch);
                throw new AssertionError("accepted stale revision");
            } catch (Server.Failure conflict) {
                assert conflict.code.equals("CONFLICT");
            }
            status = 200;
        }
    }

    private static void entryBounds(Server server, Session session) throws Exception {
        String id = "01994860-38b2-7123-8316-78234be12231";
        String revision = "9007199254740993";
        String patch = "{\"title\":\"Plan travel\"}";
        String description = "\\u000b".repeat(24 * 1024);
        for (Server.Route route : new Server.Route[]{Server.Route.GOAL, Server.Route.PROJECT}) {
            String fields = route == Server.Route.GOAL ? ",\"order\":0"
                    : ",\"goalId\":null,\"status\":\"open\",\"archived\":false,\"start\":null,\"end\":null,\"readme\":\"\"";
            body = "{\"data\":{\"id\":\"" + id + "\",\"title\":\"Plan travel\",\"description\":\""
                    + description + "\",\"revision\":\"9007199254740994\",\"icon\":\"\",\"color\":null"
                    + ",\"createdAt\":\"2030-01-01T00:00:00Z\",\"updatedAt\":\"2030-01-01T00:00:00Z\""
                    + fields + "}}";
            assert body.length() > 128 * 1024;
            assert server.entry(route, session, id, null, null).body.equals(body);
            assert server.entry(route, session, id, revision, patch).body.equals(body);
            body += " ".repeat(2 * 1024 * 1024 - body.length());
            assert server.entry(route, session, id, null, null).body.equals(body);
            body += " ";
            rejects(() -> server.entry(route, session, id, null, null));
            rejects(() -> server.entry(route, session, id, revision, patch));
        }
        body = "{}";
    }

    private static void createEntries(Server server, Session session) throws Exception {
        String id = "01994860-38b2-7123-8316-78234be12231";
        String revision = "9007199254740994";
        String input = "{\"title\":\"Plan travel\"}";
        rejects(() -> server.createEntry(Server.Route.CREATE, session, input));
        for (Server.Route route : new Server.Route[]{Server.Route.CREATE_GOAL, Server.Route.CREATE_PROJECT}) {
            String path = route == Server.Route.CREATE_GOAL ? "/api/v1/goals" : "/api/v1/projects";
            rejects(() -> server.createEntry(route, null, input));
            rejects(() -> server.request(route, session, input, null, 0));
            rejects(() -> server.createEntry(route, session, input));
            status = 201;
            location = path + "/" + id;
            Server.Reply created = server.createEntry(route, session, input);
            created.checkEntry(route, id, revision);
            rejects(() -> created.checkEntry(route, "01994860-38b2-7123-8316-78234be12232", revision));
            rejects(() -> created.checkEntry(route, id, "9007199254740993"));
            rejects(() -> new Server.Reply("{}", "W/" + Server.tag(revision), location)
                    .checkEntry(route, id, revision));
            rejects(() -> new Server.Reply("{}", Server.tag(revision), ORIGIN + location)
                    .checkEntry(route, id, revision));
            assert connection.getURL().toString().equals(ORIGIN + path);
            assert connection.getRequestMethod().equals("POST");
            assert !connection.getInstanceFollowRedirects() && !connection.getUseCaches();
            assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
            assert connection.getRequestProperty("Content-Type").equals("application/json");
            assert connection.getRequestProperty("If-Match") == null;
            assert connection.output.toString("UTF-8").equals(input);
            location = null;
            status = 200;
        }
    }

    private static void taskTime(Server server, Session session) throws Exception {
        String project = "01994860-38b2-7123-8316-78234be12231";
        String task = "01994860-38b2-7123-8316-78234be12233";
        String path = ORIGIN + "/api/v1/projects/" + project + "/tasks/" + task + "/links";
        server.taskTime(session, project, task, null);
        assert connection.getURL().toString().equals(path);
        assert connection.getRequestMethod().equals("GET") && connection.output.size() == 0;
        String link = "{\"server\":\"https://taskies.example.org\",\"id\":\"original-task\"}";
        server.taskTime(session, project, task, link);
        assert connection.getURL().toString().equals(path + "/taskies-time");
        assert connection.getRequestMethod().equals("POST");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert connection.output.toString("UTF-8").equals(link);
        rejects(() -> server.taskTime(null, project, task, null));
        rejects(() -> server.taskTime(session, project, "../other", link));
        rejects(() -> server.taskTime(session, project, task, "x".repeat(8193)));
        rejects(() -> server.request(Server.Route.TIME_LINKS, session, null, project, 0));
        rejects(() -> server.request(Server.Route.IMPORTED_TIME, session, link, project, 0));
    }

    private static void table(Server server, Session session) throws Exception {
        String project = "01994860-38b2-7123-8316-78234be12231";
        String view = "01994860-38b2-7123-8316-78234be12232";
        String path = ORIGIN + "/api/v1/projects/" + project + "/views/" + view;
        String revision = "9007199254740994";
        Server.Reply rows = server.table(session, project, view, 100);
        assert connection.getURL().toString().equals(path + "/tasks?limit=20&offset=100");
        assert connection.getRequestMethod().equals("GET") && connection.output.size() == 0;
        assert connection.getRequestProperty("If-Match") == null;
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert !connection.getInstanceFollowRedirects() && !connection.getUseCaches();
        rows.checkView(revision);
        rejects(() -> rows.checkView("9007199254740993"));
        rejects(() -> new Server.Reply("{}", null, null).checkView(revision));
        rejects(() -> server.table(null, project, view, 0));
        rejects(() -> server.table(new Session(ORIGIN, OWNER, 1, TOKEN), project, view, 0));
        rejects(() -> server.table(session, project, view, -20));
        rejects(() -> server.table(session, project, view, 21));
        rejects(() -> server.view(Server.Route.TABLE, session, project, view));
        rejects(() -> server.request(Server.Route.TABLE, session, null, project, 0));
        for (String invalid : new String[]{UUID.randomUUID().toString(), "../task", view + "?limit=1"}) {
            rejects(() -> server.table(session, invalid, view, 0));
            rejects(() -> server.table(session, project, invalid, 0));
        }
        server.tableAggregates(session, project, view, revision, "status");
        assert connection.getURL().toString().equals(path + "/aggregates?field=estimate&groupBy=status");
        assert connection.getRequestMethod().equals("GET");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert !connection.getInstanceFollowRedirects();
        rejects(() -> server.tableAggregates(session, project, view, "9007199254740993", "status"));
        rejects(() -> server.tableAggregates(session, project, view, revision, "status&filter="));
        rejects(() -> server.tableAggregates(session, project, "../other", revision, "priority"));
        rejects(() -> server.tableAggregates(new Session("https://other.example.com", OWNER, Long.MAX_VALUE, TOKEN),
                project, view, revision, "priority"));
        rejects(() -> server.view(Server.Route.AGGREGATES, session, project, view));
        server.tableIterationProgress(session, project, view, revision, 12);
        assert connection.getURL().toString().equals(path + "/iteration-progress?limit=12&offset=12");
        assert connection.getRequestMethod().equals("GET") && connection.output.size() == 0;
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        rejects(() -> server.tableIterationProgress(null, project, view, revision, 0));
        rejects(() -> server.tableIterationProgress(session, project, view, revision, 1));
        rejects(() -> server.tableIterationProgress(session, project, view, revision, -12));
        rejects(() -> server.tableIterationProgress(session, project, "../other", revision, 0));
        rejects(() -> server.tableIterationProgress(session, project, view, "9007199254740993", 0));
        rejects(() -> server.view(Server.Route.ITERATION_PROGRESS, session, project, view));
        Server.checkTablePage(80, 20, 107);
        Server.checkTablePage(100, 7, 107);
        Server.checkTablePage(120, 0, 107);
        rejects(() -> Server.checkTablePage(100, 0, 107));
        rejects(() -> Server.checkTablePage(100, 8, 107));
        rejects(() -> Server.checkTablePage(0, 0, -1));
        for (int failure : new int[]{201, 301, 401, 403, 404, 500}) {
            status = failure;
            rejects(() -> server.table(session, project, view, 0));
        }
        status = 200;
    }

    private static void boards(Server server, Session session) throws Exception {
        String project = "01994860-38b2-7123-8316-78234be12231";
        String view = "01994860-38b2-7123-8316-78234be12232";
        String task = "01994860-38b2-7123-8316-78234be12233";
        String other = "01994860-38b2-7123-8316-78234be12234";
        String path = ORIGIN + "/api/v1/projects/" + project + "/views";
        String revision = "9007199254740994";
        server.view(Server.Route.VIEWS, session, project, null);
        assert connection.getURL().toString().equals(path + "?limit=100&offset=0");
        rejects(() -> server.view(Server.Route.VIEWS, session, project, view));
        rejects(() -> server.view(Server.Route.VIEW, null, project, view));
        rejects(() -> server.view(Server.Route.MOVE, session, project, view));
        rejects(() -> server.request(Server.Route.CARDS, session, null, project, 0));
        server.view(Server.Route.VIEW, session, project, view).check(revision);
        assert connection.getURL().toString().equals(path + "/" + view);
        server.view(Server.Route.LIMITS, session, project, view).check(revision);
        assert connection.getURL().toString().equals(path + "/" + view + "/wip-limits");
        Server.Reply cards = server.view(Server.Route.CARDS, session, project, view);
        assert connection.getURL().toString().equals(path + "/" + view + "/tasks?limit=100&offset=0");
        assert connection.getRequestMethod().equals("GET");
        cards.checkView(revision);
        rejects(() -> cards.check(revision));
        rejects(() -> cards.checkView("1"));
        rejects(() -> new Server.Reply("{}", Server.tag(revision), null).checkView(revision));
        rejects(() -> new Server.Reply("{}", null, null).checkView(revision));
        for (String invalid : new String[]{UUID.randomUUID().toString(), "../task", view + "?limit=1"}) {
            rejects(() -> server.view(Server.Route.VIEW, session, invalid, view));
            rejects(() -> server.view(Server.Route.CARDS, session, project, invalid));
            rejects(() -> server.move(session, project, view, invalid, "1", "{}"));
            rejects(() -> Server.position(task, "1", invalid, null, null));
        }
        rejects(() -> Server.position(task, "1", other, other, null));
        rejects(() -> Server.position(task, "1", null, task, null));
        rejects(() -> Server.position(task, "01", null, null, null));
        rejects(() -> Server.position(task, "1", null, null, "done\""));
        assert Server.position(task, "2", null, other, null).equals(
                "{\"taskRevision\":\"2\",\"previousId\":null,\"nextId\":\"" + other + "\"}");
        String input = Server.position(task, "3", other, null, "inProgress");
        rejects(() -> server.move(session, project, view, task, "*", input));
        server.move(session, project, view, task, "9007199254740993", input).check(revision);
        assert connection.getURL().toString().equals(path + "/" + view + "/tasks/" + task + "/move");
        assert connection.getRequestMethod().equals("POST");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert connection.getRequestProperty("If-Match").equals("\"9007199254740993\"");
        assert connection.output.toString("UTF-8").equals("{\"taskRevision\":\"3\",\"previousId\":\"" + other
                + "\",\"nextId\":null,\"status\":\"inProgress\"}");
        for (int failure : new int[]{201, 202, 301, 404, 409, 412, 422, 500}) {
            status = failure;
            rejects(() -> server.move(session, project, view, task, revision, input));
        }
        status = 200;
    }

    private static void roadmap(Server server, Session session) throws Exception {
        String project = "01994860-38b2-7123-8316-78234be12231";
        String view = "01994860-38b2-7123-8316-78234be12232";
        String task = "01994860-38b2-7123-8316-78234be12233";
        String path = ORIGIN + "/api/v1/projects/" + project + "/views/" + view;
        String revision = "9007199254740994";
        String taskRevision = "9007199254740993";
        Server.Reply rows = server.view(Server.Route.ROADMAP, session, project, view);
        rows.checkView(revision);
        rejects(() -> rows.check(revision));
        assert connection.getURL().toString().equals(path + "/roadmap-tasks?limit=100&offset=0");
        assert connection.getRequestMethod().equals("GET");
        rejects(() -> server.view(Server.Route.DATES, session, project, view));
        rejects(() -> server.request(Server.Route.DATES, session, "{}", project, 0));
        rejects(() -> server.view(Server.Route.ROADMAP, session, project, null));
        rejects(() -> server.dates(null, project, view, task, revision, taskRevision, null, null));
        for (String id : new String[]{UUID.randomUUID().toString(), "../task", view + "?limit=1"}) {
            rejects(() -> server.dates(session, id, view, task, revision, taskRevision, null, null));
            rejects(() -> server.dates(session, project, id, task, revision, taskRevision, null, null));
            rejects(() -> server.dates(session, project, view, id, revision, taskRevision, null, null));
        }
        for (String invalid : new String[]{"", "01", "*", "9223372036854775808"}) {
            rejects(() -> server.dates(session, project, view, task, invalid, taskRevision, null, null));
            rejects(() -> server.dates(session, project, view, task, revision, invalid, null, null));
        }
        for (String invalid : new String[]{"", "0000-02-01", "1500-02-29", "2024-00-01",
                "2024-13-01", "2023-02-29", "2024-1-01", "2024-02-29\""}) {
            rejects(() -> server.dates(session, project, view, task, revision, taskRevision, invalid, null));
        }
        rejects(() -> server.dates(session, project, view, task, revision, taskRevision, "2024-03-01", "2024-02-29"));
        Server.Reply saved = server.dates(session, project, view, task, revision, taskRevision, null, "2024-02-29");
        saved.checkView(revision);
        rejects(() -> saved.checkView(taskRevision));
        rejects(() -> saved.check(revision));
        assert connection.getURL().toString().equals(path + "/tasks/" + task + "/dates");
        assert connection.getRequestMethod().equals("PUT");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert connection.getRequestProperty("If-Match").equals("\"9007199254740994\"");
        assert !connection.getInstanceFollowRedirects() && !connection.getUseCaches();
        assert connection.output.toString("UTF-8").equals(
                "{\"taskRevision\":\"9007199254740993\",\"start\":null,\"end\":\"2024-02-29\"}");
        server.dates(session, project, view, task, revision, "4", null, null);
        assert connection.output.toString("UTF-8").equals("{\"taskRevision\":\"4\",\"start\":null,\"end\":null}");
        for (int failure : new int[]{201, 202, 301, 401, 403, 404, 409, 412, 422, 500}) {
            status = failure;
            rejects(() -> server.dates(session, project, view, task, revision, taskRevision, null, null));
        }
        status = 200;
    }

    private static void changes(Server server, Session session) throws Exception {
        URL url = server.url(Server.Route.CHANGES, null, 0);
        assert url.toString().equals(ORIGIN + "/api/v1/changes/stream");
        ArrayList<String> values = new ArrayList<>();
        rejects(() -> server.changes((Fake) url.openConnection(), session, values::add));
        type = "text/event-stream; charset=utf-8";
        body = ": keepalive\n\nevent: cursor\ndata: 0\n\n"
                + "event: cursor\r\ndata: 9223372036854775807\r\n\r\n"
                + "event: cursor\ndata: 2\n";
        server.changes((Fake) url.openConnection(), session, values::add);
        assert values.equals(Arrays.asList("0", "9223372036854775807"));
        assert connection.getRequestProperty("Accept").equals("text/event-stream");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert connection.getReadTimeout() > 15000;
        assert !connection.getInstanceFollowRedirects() && !connection.getUseCaches();
        values.clear();
        for (String invalid : new String[]{TOKEN, "", "-1", "01", "9223372036854775808", "3\ndata: 2"}) {
            body = "event: cursor\ndata: " + invalid + "\n\n";
            rejects(() -> server.changes((Fake) url.openConnection(), session, values::add));
        }
        for (String invalid : new String[]{"event: user\ndata: 2\n\n", "data: 2\n\n",
                ":" + new String(new char[129]), new String(new char[4096]).replace('\0', '\n')}) {
            body = invalid;
            rejects(() -> server.changes((Fake) url.openConnection(), session, values::add));
        }
        for (int failure : new int[]{301, 307, 401, 403, 429, 500}) {
            status = failure;
            try {
                server.changes((Fake) url.openConnection(), session, values::add);
                throw new AssertionError("accepted failed stream");
            } catch (Server.Failure rejected) {
                assert rejected.code.equals("DENIED") == (failure == 401 || failure == 403);
            }
        }
        assert values.isEmpty();
        status = 200;
        body = "{}";
    }

    private static final class TestArchive implements Backup.Archive {
        final ByteArrayOutputStream stored = new ByteArrayOutputStream();
        boolean closed;

        public InputStream read() {
            assert !closed;
            return new ByteArrayInputStream(stored.toByteArray());
        }

        public OutputStream write() {
            assert !closed;
            return stored;
        }

        public long size() { return stored.size(); }

        public void close() { closed = true; }
    }

    private static final class BackupDevice implements Backup.Device {
        byte[] reviewed;
        String password;
        String replacement;
        String transfer;
        String selection;
        boolean refuse;

        public String backup(Session expected, String name, Backup.Archive archive, String selection,
                String password, String replacement, String transfer) throws Exception {
            assert OWNER.equals(expected.owner) && TOKEN.equals(expected.token);
            this.password = password;
            this.replacement = replacement;
            this.transfer = transfer;
            if (refuse) throw new Server.Failure("INVALID_BACKUP");
            switch (name) {
                case "writeBackup":
                    this.selection = selection;
                    try (OutputStream output = archive.write()) {
                        output.write(new byte[]{1, 2, 3});
                    }
                    return "{\"omissions\":[\"One missing attachment\"]}";
                case "previewBackup":
                    try (InputStream input = archive.read()) {
                        reviewed = input.readAllBytes();
                    }
                    break;
                case "restoreBackup":
                    try (InputStream input = archive.read()) {
                        assert Arrays.equals(input.readAllBytes(), reviewed);
                    }
                    break;
                default:
                    throw new AssertionError(name);
            }
            return "{}";
        }

        public Server.Answer request(String method, String path, String condition, String input) {
            throw new AssertionError("Unexpected planning request");
        }

        public String chat(String path, String input) { throw new AssertionError(); }
    }

    private static void backups(Server server, Session session) throws Exception {
        File directory = java.nio.file.Files.createTempDirectory("preview").toFile();
        BackupDevice device = new BackupDevice();
        Session unlocked = session.with(device);
        Backup.Scratch scratch = folder -> {
            assert folder.equals(directory);
            return new TestArchive();
        };
        Backup backup = new Backup(server, unlocked, scratch);
        Backup.Result<String> receipt = (handle, summary) -> {
            assert directory.list().length == 0;
            assert summary.equals("{}");
            return handle;
        };
        String selection = "{\"includeAttachments\":false}";
        String password = "ñ\r\n🎵";
        ByteArrayOutputStream output = new ByteArrayOutputStream();
        rejects(() -> new Backup(server, session, scratch)
                .save(directory, selection, null, copy -> copy.copy(output)));
        rejects(() -> new Backup(new Server("https://other.example.com"), unlocked, scratch)
                .save(directory, selection, null, copy -> copy.copy(output)));
        String saved = backup.save(directory, selection, password, copy -> copy.copy(output));
        assert saved.equals("{\"omissions\":[\"One missing attachment\"]}");
        assert Arrays.equals(output.toByteArray(), new byte[]{1, 2, 3});
        assert selection.equals(device.selection) && password.equals(device.password);
        rejects(() -> backup.preview(directory, new ByteArrayInputStream(new byte[0]), null, receipt));
        byte[] original = {0, 1, 2, 3, -1};
        byte[] selected = original.clone();
        Runnable unexpected = () -> { throw new AssertionError("Unexpected cancellation"); };
        String handle = backup.transfer(() -> backup.preview(
                directory, new ByteArrayInputStream(selected), null, receipt), unexpected);
        assert Arrays.equals(device.reviewed, original);
        selected[0] = 1;
        rejects(() -> backup.restore(UUID.randomUUID().toString(), null, null, null));
        Session other = new Session(ORIGIN, UUID.randomUUID().toString(), Long.MAX_VALUE, TOKEN).with(device);
        rejects(() -> new Backup(server, other, scratch).restore(handle, null, null, null));
        Session renewed = new Session(ORIGIN, OWNER, Long.MAX_VALUE, "Z" + TOKEN.substring(1)).with(device);
        rejects(() -> new Backup(server, renewed, scratch).restore(handle, null, null, null));
        assert new Backup(server, unlocked, scratch).restore(handle, null, null, null).equals("{}");
        rejects(() -> backup.restore(handle, null, null, null));

        String confirmation = "ab".repeat(32);
        for (String credential : new String[]{null, password}) {
            String replacement = backup.preview(
                    directory, new ByteArrayInputStream(selected), credential, receipt);
            assert backup.restore(replacement, credential, confirmation, null).equals("{}");
            assert confirmation.equals(device.replacement) && device.transfer == null;
        }
        String transfer = backup.preview(directory, new ByteArrayInputStream(selected), null, receipt);
        assert backup.restore(transfer, null, null, confirmation).equals("{}");
        assert confirmation.equals(device.transfer) && device.replacement == null;

        String discarded = backup.preview(directory, new ByteArrayInputStream(selected), null, receipt);
        backup.discard(discarded);
        rejects(() -> backup.restore(discarded, null, null, null));
        String failed = backup.preview(directory, new ByteArrayInputStream(selected), password, receipt);
        device.refuse = true;
        fails("INVALID_BACKUP", () -> backup.restore(failed, "wrong", null, null));
        device.refuse = false;
        rejects(() -> backup.restore(failed, password, null, null));
        String stale = backup.preview(directory, new ByteArrayInputStream(selected), null, receipt);
        Backup.reset();
        rejects(() -> backup.save(directory, selection, null, copy -> copy.copy(output)));
        rejects(() -> new Backup(server, unlocked, scratch).restore(stale, null, null, null));
        assert directory.delete();
        Backup interrupted = new Backup(server, unlocked, scratch);
        java.util.concurrent.CountDownLatch aborted = new java.util.concurrent.CountDownLatch(1);
        rejects(() -> interrupted.transfer(() -> {
            Backup.reset();
            assert aborted.await(2, java.util.concurrent.TimeUnit.SECONDS);
            return null;
        }, aborted::countDown));
        assert interrupted.cancelled();
    }

    private static void sealedFiles(Server server, Session session) throws Exception {
        String id = "018f6b9d-d988-7481-b11f-b62224807b77";
        String upload = "/api/v1/sealed/spaces/" + OWNER + "/files?accountHistory=" + id;
        String download = "/api/v1/sealed/files/" + id;
        File archive = File.createTempFile("sealed-file", null);
        try {
            java.nio.file.Files.write(archive.toPath(), new byte[]{1, 2, 3});
            status = 201;
            assert server.sealedFile(server.sealedConnection(upload), session, "POST", upload, archive)
                    .equals("{}");
            assert connection.complete();
            assert Arrays.equals(connection.output.toByteArray(), new byte[]{1, 2, 3});
            assert connection.getRequestProperty("Content-Type").equals("application/octet-stream");
            assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
            assert connection.getRequestProperty("X-Milestones-Owner").equals(OWNER);
            assert !connection.getInstanceFollowRedirects() && !connection.getUseCaches();

            status = 200;
            type = "application/octet-stream";
            body = "encrypted sample";
            assert server.sealedFile(server.sealedConnection(download), session, "GET", download, archive)
                    .isEmpty();
            assert java.nio.file.Files.readString(archive.toPath()).equals(body);
            assert connection.getRequestProperty("Accept").equals(type);
            rejects(() -> server.sealedFile(server.sealedConnection(download), session, "POST", download, archive));
            rejects(() -> server.sealedFile(server.sealedConnection(upload), session, "GET", upload, archive));
            status = 307;
            rejects(() -> server.sealedFile(server.sealedConnection(download), session, "GET", download, archive));
            status = 404;
            body = "{}";
            type = "application/json";
            assert server.sealedFile(server.sealedConnection(download), session, "GET", download, archive)
                    .equals("{}");
            assert java.nio.file.Files.readString(archive.toPath()).equals("encrypted sample");
        } finally {
            assert archive.delete();
            status = 200;
        }
    }

    private static void assistant(Server server, Session session) throws Exception {
        assert server.request(Server.Route.AI_PROVIDER, session, null, null, 0).equals("{}");
        assert connection.getURL().toString().equals(ORIGIN + "/api/v1/ai/provider");
        rejects(() -> server.request(Server.Route.AI_CHAT, session, "{}", null, 0));

        String preferenceProject = "01994860-38b2-7123-8316-78234be12231";
        String privacy = ORIGIN + "/api/v1/ai/projects/" + preferenceProject + "/privacy";
        assert server.assistantPrivacy(session, preferenceProject, null).equals("{}");
        assert connection.getURL().toString().equals(privacy) && connection.getRequestMethod().equals("GET");
        assert server.assistantPrivacy(session, preferenceProject, true).equals("{}");
        assert connection.getURL().toString().equals(privacy) && connection.getRequestMethod().equals("PUT");
        assert connection.output.toString("UTF-8").equals("{\"excluded\":true}");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        rejects(() -> server.assistantPrivacy(session, "../provider", true));

        String prompt = "{\"prompt\":\"Plan one task.\"}";
        type = "text/event-stream; charset=utf-8";
        body = "event: done\ndata: {}\n\n";
        assert server.chat(server.chatConnection(null), session, prompt).equals(body);
        assert connection.getURL().toString().equals(ORIGIN + "/api/v1/ai/chat");
        assert !connection.getInstanceFollowRedirects() && !connection.getUseCaches();
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert connection.getRequestMethod().equals("POST");
        assert connection.output.toString("UTF-8").equals(prompt);
        assert connection.complete();

        String project = "01994860-38b2-7123-8316-78234be12231";
        assert server.chat(server.chatConnection(project), session, prompt).equals(body);
        assert connection.getURL().toString().equals(ORIGIN + "/api/v1/ai/projects/" + project + "/chat");
        rejects(() -> server.chatConnection("../provider"));

        String goal = "01994860-38b2-7123-8316-78234be12236";
        String goalTurn = "{\"turn\":" + prompt + ",\"sendGoalData\":true}";
        assert server.chat(server.goalChatConnection(goal), session, goalTurn).equals(body);
        assert connection.getURL().toString().equals(ORIGIN + "/api/v1/ai/goals/" + goal + "/chat");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert connection.getRequestMethod().equals("POST");
        assert connection.output.toString("UTF-8").equals(goalTurn);
        assert !connection.getInstanceFollowRedirects() && connection.complete();
        rejects(() -> server.goalChatConnection("../provider"));

        String task = "01994860-38b2-7123-8316-78234be12238";
        String taskTurn = "{\"turn\":" + prompt + ",\"sendTaskData\":true}";
        assert server.chat(server.taskChatConnection(project, task), session, taskTurn).equals(body);
        assert connection.getURL().toString().equals(ORIGIN + "/api/v1/ai/projects/" + project + "/tasks/" + task + "/chat");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert connection.getRequestMethod().equals("POST");
        assert connection.output.toString("UTF-8").equals(taskTurn);
        assert !connection.getInstanceFollowRedirects() && connection.complete();
        rejects(() -> server.taskChatConnection(project, "../provider"));

        String view = "01994860-38b2-7123-8316-78234be12240";
        String viewTurn = "{\"turn\":" + prompt + ",\"sendViewData\":true}";
        assert server.chat(server.viewChatConnection(project, view), session, viewTurn).equals(body);
        assert connection.getURL().toString().equals(ORIGIN + "/api/v1/ai/projects/" + project + "/views/" + view + "/chat");
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert connection.getRequestMethod().equals("POST");
        assert connection.output.toString("UTF-8").equals(viewTurn);
        assert !connection.getInstanceFollowRedirects() && connection.complete();
        rejects(() -> server.viewChatConnection(project, "../provider"));

        status = 422;
        try {
            server.chat(server.chatConnection(project), session, prompt);
            throw new AssertionError("accepted an excluded project");
        } catch (Server.Failure denied) {
            assert denied.code.equals("PROJECT_ASSISTANT_EXCLUDED");
        }
        status = 307;
        rejects(() -> server.chat(server.chatConnection(null), session, prompt));
        status = 200;
        body = "x".repeat(512 * 1024 + 1);
        rejects(() -> server.chat(server.chatConnection(null), session, prompt));
        body = "{}";
        type = "application/json";
    }

    /** Answers like the engine, which never reaches a network here. */
    private static final class Unlocked implements Server.Device {
        final ArrayList<String> asked = new ArrayList<>();
        int answer = 200;

        public Server.Answer request(String method, String path, String condition, String input) {
            asked.add(method + " " + path + " " + condition + " " + input);
            return new Server.Answer() {
                public int status() { return answer; }
                public String header(String name) {
                    return name.equals("ETag") ? "\"9007199254740994\"" : OWNER;
                }
                public InputStream body() { return new ByteArrayInputStream("{\"sealed\":1}".getBytes()); }
            };
        }

        public String chat(String path, String input) { throw new AssertionError(); }
    }

    private static void fails(String code, Attempt action) throws Exception {
        try {
            action.run();
            throw new AssertionError("expected " + code);
        } catch (Server.Failure failure) {
            assert failure.code.equals(code) : failure.code;
        }
    }

    private static void encrypted(Server server, Session plain) throws Exception {
        String project = "01994860-38b2-7123-8316-78234be12231";
        String patch = "{\"title\":\"Rhubarb\"}";
        connection = null;
        Session locked = plain.with(Server.LOCKED);
        for (Server.Route route : Server.Route.values()) {
            if (!route.planning() || route == Server.Route.AI_CHAT) continue;
            try {
                server.request(route, locked, route.write ? patch : null, project, 0);
                throw new AssertionError("answered while locked");
            } catch (Server.Failure failure) {
                assert failure.code.equals("LOCKED") || failure.code.equals("INVALID");
            }
        }
        fails("LOCKED", () -> server.search(locked, "Rhubarb", 0));
        fails("LOCKED", () -> server.entry(Server.Route.PROJECT, locked, project, "1", patch));
        fails("LOCKED", () -> server.create(locked, project, patch, "1"));
        fails("LOCKED", () -> server.assistantPrivacy(locked, project, true));
        fails("LOCKED", () -> new Backup(server, locked, directory -> {
            throw new AssertionError("A locked account opened backup staging");
        }).check());
        assert connection == null : "a locked account reached the server";

        Unlocked device = new Unlocked();
        Session session = plain.with(device);
        assert server.page(Server.Route.PROJECTS, session, null, 0, true).equals("{\"sealed\":1}");
        server.entry(Server.Route.PROJECT, session, project, "3", patch).check("9007199254740994");
        assert device.asked.equals(Arrays.asList(
                "GET /api/v1/projects?limit=100&offset=0&archived=true null null",
                "PATCH /api/v1/projects/" + project + " \"3\" " + patch));
        device.answer = 412;
        fails("CONFLICT", () -> server.entry(Server.Route.PROJECT, session, project, "3", patch));
        fails("LOCKED", () -> new Backup(server, session, directory -> {
            throw new AssertionError("A backup tried to use the server instead of the device");
        }).check());
        Session ended = new Session(ORIGIN, OWNER, 1, TOKEN).with(device);
        fails("DENIED", () -> server.search(ended, "Rhubarb", 0));
        assert connection == null : "an unlocked account reached the server";

        // These say nothing about the records.
        assert server.request(Server.Route.VAULT, locked, null, null, 0).equals("{}");
        assert connection.getURL().toString().equals(ORIGIN + "/api/auth/vault");

        // The account was encrypted since on another device.
        body = "{\"error\":\"This account is encrypted.\",\"code\":\"ACCOUNT_ENCRYPTED\"}";
        for (int refused : new int[]{409, 422}) {
            status = refused;
            fails("LOCKED", () -> server.search(plain, "trip", 0));
            fails("LOCKED", () -> server.entry(Server.Route.PROJECT, plain, project, "3", patch));
            fails("LOCKED", () -> server.chat(server.chatConnection(project), plain, "{}"));
        }

        assert server.sealed(server.sealedConnection("/api/auth/vault"), plain, "GET", null).equals(body);
        status = 200;
        body = "{}";
        String records = "/api/v1/sealed/spaces/" + project + "/records?after=0&limit=1000";
        assert server.sealed(server.sealedConnection(records), locked, "POST", "{\"sealed\":\"x\"}").equals("{}");
        assert connection.getURL().toString().equals(ORIGIN + records);
        assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
        assert connection.output.toString("UTF-8").equals("{\"sealed\":\"x\"}");
        assert !connection.getInstanceFollowRedirects() && connection.complete();
        for (String invalid : new String[]{"/api/v1/projects", "/api/v1/sealedx", "/api/auth/logout", "@other.example.com",
                "/api/v1/sealed/../projects", "/api/v1/sealed/%2e%2e/projects", "/api/auth/vault#x"})
            rejects(() -> server.sealedConnection(invalid));
        status = 307;
        rejects(() -> server.sealed(server.sealedConnection("/api/v1/sealed"), plain, "GET", null));
        status = 200;

        type = "text/event-stream";
        String context = "x".repeat(20000);
        server.chat(server.contextChatConnection(), session, context);
        assert connection.getURL().toString().equals(ORIGIN + Server.CONTEXT_CHAT);
        rejects(() -> server.chat(server.contextChatConnection(), session, "x".repeat(32769)));
        type = "application/json";
    }

    private static void memory() throws Exception {
        File directory = File.createTempFile("vault-memory", null);
        assert directory.delete();
        ArrayList<File> synced = new ArrayList<>();
        Memory memory = new Memory(directory, synced::add);
        String place = "a".repeat(43);
        String other = "b".repeat(43);
        String seen = "{\"memory\":{\"access\":\"only_my_devices\",\"epoch\":2},\"sealedGroups\":\""
                + "x".repeat(48 * 1024) + "\"}";
        assert memory.seen(place) == null && !directory.exists();
        memory.see(place, seen.getBytes(StandardCharsets.UTF_8));
        memory.see(other, "{}".getBytes(StandardCharsets.UTF_8));
        assert synced.equals(Arrays.asList(directory, directory.getParentFile(), directory,
                directory.getParentFile()));
        try {
            memory.see(place, new byte[Memory.MAX_BYTES + 1]);
            throw new AssertionError("accepted oversized vault memory");
        } catch (IOException expected) {
            assert memory.seen(place).equals(seen);
        }

        // A restart reads the same sign-in location even when the server changes its account ID.
        AtomicBoolean failOnce = new AtomicBoolean(true);
        memory = new Memory(directory, path -> {
            synced.add(path);
            if (failOnce.getAndSet(false)) throw new IOException("directory sync failed");
        });
        assert memory.seen(place).equals(seen);
        assert memory.seen(other).equals("{}");
        try {
            memory.forget(place);
            throw new AssertionError("forgot without syncing vault memory");
        } catch (IOException expected) {
            assert memory.seen(place) == null;
        }
        memory.forget(place);
        assert synced.subList(4, synced.size()).equals(Arrays.asList(directory, directory));
        assert memory.seen(place) == null && memory.seen(other).equals("{}");
        memory.forget(other);
        assert directory.delete();
    }

    private static String someone() {
        return "01994860-38b2-7123-8316-78234be12231";
    }

    public static void main(String[] args) throws Exception {
        if (!ReaderTest.class.desiredAssertionStatus()) throw new AssertionError("Run with -ea");
        URL.setURLStreamHandlerFactory(protocol -> !"https".equals(protocol) ? null : new URLStreamHandler() {
            protected Fake openConnection(URL url) { return connection = new Fake(url); }
        });
        Server server = new Server("https://Planner.example.com:8443/");
        assert server.origin.equals(ORIGIN);
        assert new Server("https://[::1]:443").origin.equals("https://[::1]");
        for (String invalid : new String[]{"", "http://host", "https://user@host", "https://host:0",
                "https://host:", "https://host:65536", "https://host?", "https://host#",
                "https://host/path", "https://host//", "https://host\\@remote", "https://host%2fother",
                "https://host\r\nHeader:true", "file:///data", "https://host/../"}) {
            rejects(() -> new Server(invalid));
        }
        String id = UUID.randomUUID().toString();
        assert server.url(Server.Route.TASKS, id, 20).toString()
                .equals(ORIGIN + "/api/v1/projects/" + id + "/tasks?limit=20&offset=20");
        rejects(() -> server.url(Server.Route.TASKS, "../auth/me?x", 0));
        rejects(() -> server.url(Server.Route.PROJECTS, null, -1));
        rejects(() -> Server.read(new ByteArrayInputStream(new byte[11]), 10));
        assert Server.read(new ByteArrayInputStream(new byte[10]), 10).length() == 10;
        assert Session.expiry("2027-01-01T00:00:00.654321Z") == 1798761600000L;
        Session session = new Session(ORIGIN, OWNER, Long.MAX_VALUE, TOKEN);
        rejects(() -> new Session(ORIGIN, OWNER, 1, TOKEN).check(ORIGIN, OWNER));
        rejects(() -> session.check("https://other.example.com", OWNER));
        rejects(() -> session.check(ORIGIN, id));
        rejects(() -> session.display("Bearer " + TOKEN));
        assert !session.toString().contains(TOKEN);
        rejects(() -> server.request(Server.Route.SETUP, session, null, null, 0));
        rejects(() -> server.request(Server.Route.ME, null, null, null, 0));
        rejects(() -> server.request(Server.Route.ME, session, "{}", null, 0));
        server.request(Server.Route.SETUP, null, null, null, 0);
        assert connection.getRequestProperty("Authorization") == null;
        String identityGrant = "{\"idToken\":\"test.oidc.token\",\"nonce\":\"original-nonce\"}";
        rejects(() -> server.request(Server.Route.OIDC_SESSION, session, identityGrant, null, 0));
        server.request(Server.Route.OIDC_SESSION, null, identityGrant, null, 0);
        assert connection.getURL().toString().equals(ORIGIN + "/api/auth/oidc/session");
        assert !connection.getInstanceFollowRedirects() && !connection.getUseCaches();
        assert connection.getRequestMethod().equals("POST");
        assert connection.getRequestProperty("Authorization") == null;
        assert connection.output.toString("UTF-8").equals(identityGrant);
        for (Server.Route route : new Server.Route[]{Server.Route.ME, Server.Route.PROJECTS, Server.Route.TASKS}) {
            assert server.request(route, session, null, id, 0).equals("{}");
            assert !connection.getInstanceFollowRedirects() && !connection.getUseCaches();
            assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
            assert !connection.getURL().toString().contains(TOKEN);
        }
        sessionRequests(server, session);
        sessionRenewal(server);
        missingVault(server, session);
        passwordRequests(server, session);
        taskRequests(server, session, id);
        planning(server, session, id);
        createEntries(server, session);
        editEntries(server, session);
        entryBounds(server, session);
        table(server, session);
        taskTime(server, session);
        boards(server, session);
        roadmap(server, session);
        changes(server, session);
        assistant(server, session);
        backups(server, session);
        sealedFiles(server, session);
        encrypted(server, session);
        memory();
        owner = id;
        rejects(() -> server.request(Server.Route.PROJECTS, session, null, null, 0));
        owner = null;
        rejects(() -> server.request(Server.Route.PROJECTS, session, null, null, 0));
        for (int failure : new int[]{301, 302, 307, 308, 401, 403, 429, 500}) {
            status = failure;
            rejects(() -> server.request(Server.Route.ME, session, null, null, 0));
        }
    }
}
