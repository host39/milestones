package app.milestones;

import java.io.BufferedInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.URI;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.util.Date;
import java.util.GregorianCalendar;
import java.util.List;
import java.util.Locale;
import java.util.TimeZone;
import java.util.UUID;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;
import javax.net.ssl.HttpsURLConnection;

/** The native client has no operation for caller-supplied paths, headers or methods. */
final class Server {
    static final int MAX_PLANNING_TEXT_BYTES = 64 * 1024;
    // Match the device task handler's JSON allowance for one description and its metadata.
    private static final int MAX_DETAIL_JSON_BYTES = 6 * MAX_PLANNING_TEXT_BYTES + 4 * 1024;
    enum Route {
        SETUP("/auth/setup", false, false),
        START("/auth/opaque/login/start", true, false),
        FINISH("/auth/opaque/login/finish", true, false),
        OIDC_SESSION("/auth/oidc/session", true, false),
        ME("/auth/me", false, true),
        LOGOUT("/auth/logout", true, true),
        SESSIONS("/auth/sessions", false, true),
        END_SESSION("/auth/sessions", true, true),
        END_OTHER_SESSIONS("/auth/sessions/revoke-others", true, true),
        PASSWORD_START("/v1/account/password/start", true, true),
        PASSWORD_FINISH("/v1/account/password/finish", true, true),
        VAULT("/auth/vault", false, true),
        CHANGES("/v1/changes/stream", false, true),
        AI_PROVIDER("/v1/ai/provider", false, true),
        AI_HISTORY("/v1/ai/history", false, true),
        AI_SAVE_REPLY("/v1/ai/history", true, true),
        AI_CLEAR_HISTORY("/v1/ai/history/clear", true, true),
        AI_PROJECT_PRIVACY("/v1/ai/projects", true, true),
        AI_CHAT("/v1/ai/chat", true, true),
        GOALS("/v1/goals", false, true),
        GOAL("/v1/goals", false, true),
        PROJECTS("/v1/projects", false, true),
        PROJECT("/v1/projects", false, true),
        PROJECT_PROGRESS("/v1/projects", false, true),
        PROGRESS("/v1/planning/progress", false, true),
        OPEN_TASKS("/v1/planning/open-tasks", false, true),
        SELECTED_TASKS("/v1/planning/tasks", false, true),
        SEARCH("/v1/search", false, true),
        CREATE("/v1/projects", true, true),
        CREATE_GOAL("/v1/goals", true, true),
        CREATE_PROJECT("/v1/projects", true, true),
        TASKS("/v1/projects", false, true),
        TASK("/v1/projects", false, true),
        TIME_LINKS("/v1/projects", false, true),
        IMPORTED_TIME("/v1/projects", true, true),
        VIEWS("/v1/projects", false, true),
        VIEW("/v1/projects", false, true),
        CARDS("/v1/projects", false, true),
        TABLE("/v1/projects", false, true),
        AGGREGATES("/v1/projects", false, true),
        ITERATION_PROGRESS("/v1/projects", false, true),
        LIMITS("/v1/projects", false, true),
        ROADMAP("/v1/projects", false, true),
        DATES("/v1/projects", true, true),
        MOVE("/v1/projects", true, true);

        final String path;
        final boolean write;
        final boolean authenticated;

        Route(String path, boolean write, boolean authenticated) {
            this.path = path;
            this.write = write;
            this.authenticated = authenticated;
        }

        /** Whether it is about the account's records, which only its device reads when encrypted. */
        boolean planning() {
            return authenticated && this != ME && this != LOGOUT && this != VAULT
                    && this != CHANGES && this != AI_PROVIDER && this != SESSIONS
                    && this != END_SESSION && this != END_OTHER_SESSIONS && !password();
        }

        boolean password() { return this == PASSWORD_START || this == PASSWORD_FINISH; }
    }

    interface Answer {
        int status() throws IOException;

        String header(String name);

        /** Null when an error has none. */
        InputStream body() throws IOException;
    }

    /** Answers for an encrypted account in place of the server, which cannot read it. */
    interface Device {
        Answer request(String method, String path, String condition, String body) throws Failure;

        /** The body for {@link #CONTEXT_CHAT} that asks the assistant what the path is about. */
        String chat(String path, String body) throws Failure;
    }

    /** An encrypted account whose device is locked. */
    static final Device LOCKED = new Device() {
        @Override
        public Answer request(String method, String path, String condition, String body) throws Failure {
            throw new Failure("LOCKED");
        }

        @Override
        public String chat(String path, String body) throws Failure {
            throw new Failure("LOCKED");
        }
    };

    static final class Failure extends IOException {
        final String code;

        Failure(String code) {
            this.code = code;
        }
    }

    final String origin;

    Server(String input) throws Failure {
        try {
            URI uri = new URI(input).parseServerAuthority();
            String host = uri.getHost();
            int port = uri.getPort();
            if (input.length() > 512 || !"https".equalsIgnoreCase(uri.getScheme())
                    || host == null || uri.getRawUserInfo() != null || input.contains("%")
                    || port == 0 || port > 65535 || uri.getRawAuthority().endsWith(":")
                    || uri.getRawQuery() != null || uri.getRawFragment() != null
                    || !uri.getRawPath().matches("/?")) {
                throw new Failure("ORIGIN");
            }
            origin = "https://" + host.toLowerCase(Locale.ROOT)
                    + (port == -1 || port == 443 ? "" : ":" + port);
        } catch (java.net.URISyntaxException invalid) {
            throw new Failure("ORIGIN");
        }
    }

    static String id(String value) throws Failure {
        if (value == null || !UUID.fromString(value).toString().equals(value))
            throw new Failure("INVALID");
        return value;
    }

    private static String tasks(Route route, String project) throws Failure {
        return route.path + "/" + id(project) + "/tasks";
    }

    URL url(Route route, String project, int offset) throws IOException {
        return url(route, project, offset, false);
    }

    private URL url(Route route, String project, int offset, boolean archived) throws IOException {
        if (patchRoute(route) || creation(route) || viewRoute(route)
                || route == Route.TIME_LINKS || route == Route.IMPORTED_TIME
                || route == Route.SELECTED_TASKS || route == Route.SEARCH || route == Route.END_SESSION
                || (archived && route != Route.PROJECTS)) throw new Failure("INVALID");
        String path = route.path;
        if (route == Route.TASKS) path = tasks(route, project);
        if (route == Route.PROJECT_PROGRESS) path += "/" + record(project) + "/progress-history";
        if (page(route)) {
            if (offset < 0) throw new Failure("PAGE");
            path += "?limit=" + pageSize(route) + "&offset=" + offset;
            if (archived) path += "&archived=true";
        }
        return URI.create(origin + "/api" + path).toURL();
    }

    String request(Route route, Session session, String body, String project, int offset)
            throws IOException {
        if (route == Route.CHANGES || route == Route.AI_CHAT || route == Route.AI_PROJECT_PRIVACY || route == Route.TIME_LINKS
                || route == Route.IMPORTED_TIME || route.authenticated != (session != null) || route.write != (body != null))
            throw new Failure("INVALID");
        return send(url(route, project, offset), route, session, body, null).body;
    }

    /** Only the fixed RSAuth session list can revalidate a locally expired session. */
    String sessionStatus(Session session) throws IOException {
        if (!origin.equals(session.origin)) throw new Failure("DENIED");
        HttpsURLConnection http = (HttpsURLConnection) url(Route.SESSIONS, null, 0).openConnection();
        try {
            configure(http, null, false);
            http.setRequestProperty("Authorization", "Bearer " + session.token);
            return reply(answer(http), Route.SESSIONS, session, null).body;
        } finally {
            http.disconnect();
        }
    }

    void endSession(Session session, String current, String target) throws IOException {
        if (session == null) throw new Failure("INVALID");
        if (id(current).equals(id(target))) throw new Failure("CURRENT_SESSION");
        URL url = URI.create(origin + "/api" + Route.END_SESSION.path + "/" + target).toURL();
        send(url, Route.END_SESSION, session, null, null);
    }

    private static boolean page(Route route) {
        return directory(route) || route == Route.TASKS || route == Route.OPEN_TASKS;
    }

    private static boolean directory(Route route) {
        return route == Route.GOALS || route == Route.PROJECTS || route == Route.PROGRESS;
    }

    // The app reads the whole goal and project directory, and one screen of tasks at a time.
    static int pageSize(Route route) {
        return directory(route) ? 100 : route == Route.SEARCH ? 15 : 20;
    }

    String page(Route route, Session session, String project, int offset, boolean archived)
            throws IOException {
        if (!page(route) || session == null) throw new Failure("INVALID");
        return send(url(route, project, offset, archived), route, session, null, null).body;
    }

    static final int SELECTION_LIMIT = 50;

    String selectedTasks(Session session, List<String> projects, int offset) throws IOException {
        if (projects.isEmpty() || projects.size() > SELECTION_LIMIT) throw new Failure("INVALID");
        StringBuilder ids = new StringBuilder();
        for (String project : projects) {
            if (ids.length() > 0) ids.append(',');
            ids.append(record(project));
        }
        return query(Route.SELECTED_TASKS, session, "projectIds=" + ids, offset);
    }

    String search(Session session, String term, int offset) throws IOException {
        return query(Route.SEARCH, session, "q=" + URLEncoder.encode(term, "UTF-8"), offset);
    }

    private String query(Route route, Session session, String query, int offset) throws IOException {
        if (session == null) throw new Failure("INVALID");
        if (offset < 0) throw new Failure("PAGE");
        URL target = URI.create(origin + "/api" + route.path + "?" + query
                + "&limit=" + pageSize(route) + "&offset=" + offset).toURL();
        String body = send(target, route, session, null, null).body;
        session.check(origin, session.owner);
        return body;
    }

    Reply project(Session session, String project) throws IOException {
        if (session == null) throw new Failure("INVALID");
        URL target = URI.create(origin + "/api" + Route.PROJECT.path + "/" + id(project)).toURL();
        return send(target, Route.PROJECT, session, null, null);
    }

    Reply entry(Route route, Session session, String entry, String revision, String patch)
            throws IOException {
        if (route != Route.GOAL && route != Route.PROJECT) throw new Failure("INVALID");
        URL target = URI.create(origin + "/api" + route.path + "/" + record(entry)).toURL();
        return patch(target, route, session, revision, patch);
    }

    Reply create(Session session, String project, String body, String revision) throws IOException {
        if (session == null || body == null || revision == null) throw new Failure("INVALID");
        URL target = URI.create(origin + "/api" + tasks(Route.CREATE, project)).toURL();
        return send(target, Route.CREATE, session, body, tag(revision));
    }

    Reply createEntry(Route route, Session session, String body) throws IOException {
        if ((route != Route.CREATE_GOAL && route != Route.CREATE_PROJECT) || session == null || body == null)
            throw new Failure("INVALID");
        URL target = URI.create(origin + "/api" + route.path).toURL();
        return send(target, route, session, body, null);
    }

    private static boolean creation(Route route) {
        return route == Route.CREATE || route == Route.CREATE_GOAL || route == Route.CREATE_PROJECT;
    }

    private static boolean viewRoute(Route route) {
        return route == Route.VIEWS || route == Route.VIEW || route == Route.CARDS || route == Route.TABLE
                || route == Route.LIMITS || route == Route.MOVE
                || route == Route.ROADMAP || route == Route.DATES || route == Route.AGGREGATES
                || route == Route.ITERATION_PROGRESS;
    }

    static String record(String value) throws Failure {
        UUID uuid = UUID.fromString(value);
        if (!uuid.toString().equals(value) || uuid.variant() != 2 || uuid.version() != 7)
            throw new Failure("INVALID");
        return value;
    }

    private String views(String project) throws Failure {
        return origin + "/api" + Route.VIEWS.path + "/" + record(project) + "/views";
    }

    Reply view(Route route, Session session, String project, String view) throws IOException {
        if (session == null || !viewRoute(route) || route.write || route == Route.TABLE || route == Route.AGGREGATES
                || route == Route.ITERATION_PROGRESS || (view == null) != (route == Route.VIEWS)) throw new Failure("INVALID");
        String path = views(project);
        if (view != null) path += "/" + record(view);
        if (route == Route.CARDS) path += "/tasks";
        if (route == Route.LIMITS) path += "/wip-limits";
        if (route == Route.ROADMAP) path += "/roadmap-tasks";
        if (route == Route.VIEWS || route == Route.CARDS || route == Route.ROADMAP)
            path += "?limit=100&offset=0";
        return send(URI.create(path).toURL(), route, session, null, null);
    }

    static final int TABLE_PAGE_SIZE = 20;

    static void checkTableOffset(int offset) throws Failure {
        if (offset < 0 || offset % TABLE_PAGE_SIZE != 0) throw new Failure("PAGE");
    }

    Reply table(Session session, String project, String view, int offset) throws IOException {
        if (session == null) throw new Failure("INVALID");
        checkTableOffset(offset);
        String path = views(project) + "/" + record(view) + "/tasks?limit=" + TABLE_PAGE_SIZE
                + "&offset=" + offset;
        return send(URI.create(path).toURL(), Route.TABLE, session, null, null);
    }

    Reply tableAggregates(Session session, String project, String view, String revision, String groupBy)
            throws IOException {
        if (session == null || (!"status".equals(groupBy) && !"priority".equals(groupBy)))
            throw new Failure("INVALID");
        tag(revision);
        String path = views(project) + "/" + record(view) + "/aggregates?field=estimate&groupBy=" + groupBy;
        Reply reply = send(URI.create(path).toURL(), Route.AGGREGATES, session, null, null);
        session.check(origin, session.owner);
        reply.checkView(revision);
        return reply;
    }

    static final int ITERATION_PAGE_SIZE = 12;

    Reply tableIterationProgress(Session session, String project, String view, String revision, int offset)
            throws IOException {
        if (session == null || offset < 0 || offset % ITERATION_PAGE_SIZE != 0)
            throw new Failure("PAGE");
        tag(revision);
        String path = views(project) + "/" + record(view) + "/iteration-progress?limit="
                + ITERATION_PAGE_SIZE + "&offset=" + offset;
        Reply reply = send(URI.create(path).toURL(), Route.ITERATION_PROGRESS, session, null, null);
        session.check(origin, session.owner);
        reply.checkView(revision);
        return reply;
    }

    static void checkTablePage(int offset, int count, int total) throws Failure {
        if (total < 0 || count != Math.max(0, Math.min(TABLE_PAGE_SIZE, total - offset)))
            throw new Failure("RESPONSE");
    }

    static String position(String task, String revision, String previous, String next, String status)
            throws Failure {
        record(task);
        if (task.equals(previous) || task.equals(next) || (previous != null && previous.equals(next))
                || (status != null && !status.matches("todo|inProgress|done"))) throw new Failure("INVALID");
        return "{\"taskRevision\":" + tag(revision)
                + ",\"previousId\":" + neighbor(previous) + ",\"nextId\":" + neighbor(next)
                + (status == null ? "" : ",\"status\":\"" + status + "\"") + "}";
    }

    private static String neighbor(String value) throws Failure {
        return value == null ? "null" : "\"" + record(value) + "\"";
    }

    Reply move(Session session, String project, String view, String task, String revision, String body)
            throws IOException {
        if (session == null || body == null || revision == null) throw new Failure("INVALID");
        String path = views(project) + "/" + record(view) + "/tasks/" + record(task) + "/move";
        return send(URI.create(path).toURL(), Route.MOVE, session, body, tag(revision));
    }

    // Android API 24 has no java.time. Match the API's proleptic Gregorian dates.
    static String date(String value) throws Failure {
        if (value == null) return "null";
        if (!value.matches("[0-9]{4}-[0-9]{2}-[0-9]{2}")) throw new Failure("INVALID");
        GregorianCalendar day = new GregorianCalendar(TimeZone.getTimeZone("UTC"), Locale.ROOT);
        day.setGregorianChange(new Date(Long.MIN_VALUE));
        day.setLenient(false);
        day.clear();
        day.set(Integer.parseInt(value.substring(0, 4)), Integer.parseInt(value.substring(5, 7)) - 1,
                Integer.parseInt(value.substring(8)));
        try {
            day.getTimeInMillis();
        } catch (IllegalArgumentException invalid) {
            throw new Failure("INVALID");
        }
        return "\"" + value + "\"";
    }

    Reply dates(Session session, String project, String view, String task, String revision,
            String taskRevision, String start, String end) throws IOException {
        if (session == null || revision == null || taskRevision == null
                || (start != null && end != null && start.compareTo(end) > 0)) throw new Failure("INVALID");
        String path = views(project) + "/" + record(view) + "/tasks/" + record(task) + "/dates";
        String body = "{\"taskRevision\":" + tag(taskRevision)
                + ",\"start\":" + date(start) + ",\"end\":" + date(end) + "}";
        return send(URI.create(path).toURL(), Route.DATES, session, body, tag(revision));
    }

    static String tag(String revision) throws Failure {
        if (!revision.matches("[1-9][0-9]{0,18}")
                || (revision.length() == 19 && revision.compareTo("9223372036854775807") > 0))
            throw new Failure("INVALID");
        return "\"" + revision + "\"";
    }

    static final class Reply {
        final String body;
        private final String version;
        private final String location;

        Reply(String body, String version, String location) {
            this.body = body;
            this.version = version;
            this.location = location;
        }

        void check(String revision) throws Failure {
            if (!tag(revision).equals(version)) throw new Failure("RESPONSE");
        }

        void checkView(String revision) throws Failure {
            tag(revision);
            if (!revision.equals(version)) throw new Failure("CONFLICT");
        }

        void checkCreated(String project, String task, String revision) throws Failure {
            checkLocation(tasks(Route.CREATE, project), id(task), revision);
        }

        void checkEntry(Route route, String entry, String revision) throws Failure {
            if (route != Route.CREATE_GOAL && route != Route.CREATE_PROJECT)
                throw new Failure("INVALID");
            checkLocation(route.path, record(entry), revision);
        }

        private void checkLocation(String path, String id, String revision) throws Failure {
            check(revision);
            if (!("/api" + path + "/" + id).equals(location)) throw new Failure("RESPONSE");
        }
    }

    Reply task(Session session, String project, String task, String revision, String patch)
            throws IOException {
        URL target = URI.create(origin + "/api" + tasks(Route.TASK, project) + "/" + id(task)).toURL();
        return patch(target, Route.TASK, session, revision, patch);
    }

    Reply taskTime(Session session, String project, String task, String filter) throws IOException {
        if (session == null || (filter != null && filter.getBytes(StandardCharsets.UTF_8).length > 8192))
            throw new Failure("INVALID");
        String path = origin + "/api" + tasks(Route.TASK, record(project)) + "/" + record(task) + "/links";
        boolean entries = filter != null;
        URL target = URI.create(entries ? path + "/taskies-time" : path).toURL();
        Reply result = send(target, entries ? Route.IMPORTED_TIME : Route.TIME_LINKS, session, filter, null);
        session.check(origin, session.owner);
        return result;
    }

    private static boolean patchRoute(Route route) {
        return route == Route.TASK || route == Route.GOAL || route == Route.PROJECT;
    }

    private Reply patch(URL target, Route route, Session session, String revision, String patch) throws IOException {
        if (session == null || (revision == null) != (patch == null)) throw new Failure("INVALID");
        int limit = session.device == null ? MAX_PLANNING_TEXT_BYTES : MAX_DETAIL_JSON_BYTES;
        if (patch != null && patch.getBytes(StandardCharsets.UTF_8).length > limit)
            throw new Failure("INVALID");
        return send(target, route, session, patch, revision == null ? null : tag(revision));
    }

    void configure(HttpsURLConnection http, Session session, boolean stream) throws Failure {
        http.setInstanceFollowRedirects(false);
        http.setUseCaches(false);
        http.setConnectTimeout(8000);
        http.setReadTimeout(stream ? 22000 : 8000);
        http.setRequestProperty("Accept", stream ? "text/event-stream" : "application/json");
        http.setRequestProperty("X-Request-ID", UUID.randomUUID().toString());
        if (session != null) {
            session.check(origin, session.owner);
            http.setRequestProperty("Authorization", "Bearer " + session.token);
        }
    }

    // Only the fixed, bounded cursor frames produced by the planning API cross the bridge.
    void changes(HttpsURLConnection http, Session session, Consumer<String> cursor) throws IOException {
        configure(http, session, true);
        int status = http.getResponseCode();
        if (status == 401 || status == 403) throw new Failure("DENIED");
        String type = http.getContentType();
        if (status != 200 || type == null || !"text/event-stream".equalsIgnoreCase(type.split(";", 2)[0].trim()))
            throw new Failure("RESPONSE");
        try (InputStream input = new BufferedInputStream(http.getInputStream())) {
            StringBuilder line = new StringBuilder();
            boolean event = false;
            String value = null;
            int events = 0;
            for (int count = 0; count < 4096; count++) {
                int next = input.read();
                if (next == -1) return;
                if (next != '\n') {
                    if (next > 127 || line.length() >= 128) throw new Failure("RESPONSE");
                    line.append((char) next);
                    continue;
                }
                if (line.length() > 0 && line.charAt(line.length() - 1) == '\r')
                    line.setLength(line.length() - 1);
                String field = line.toString();
                line.setLength(0);
                if (field.startsWith(":")) continue;
                if (field.isEmpty()) {
                    if (event != (value != null)) throw new Failure("RESPONSE");
                    if (event) {
                        session.check(origin, session.owner);
                        if (++events > 24) throw new Failure("RESPONSE");
                        cursor.accept(value);
                        event = false;
                        value = null;
                    }
                } else if (!event && field.equals("event: cursor")) {
                    event = true;
                } else if (event && value == null && field.startsWith("data: ")) {
                    value = field.substring(6);
                    if (!value.equals("0")) tag(value);
                } else {
                    throw new Failure("RESPONSE");
                }
            }
            throw new Failure("RESPONSE");
        }
    }

    String assistantPrivacy(Session session, String project, Boolean excluded) throws IOException {
        if (session == null) throw new Failure("INVALID");
        Route route = Route.AI_PROJECT_PRIVACY;
        URL target = URI.create(origin + "/api" + route.path + "/" + record(project) + "/privacy").toURL();
        String body = excluded == null ? null : "{\"excluded\":" + excluded + "}";
        return send(target, route, session, body, null).body;
    }

    static final String CONTEXT_CHAT = "/api/v1/ai/context/chat";

    HttpsURLConnection contextChatConnection() throws IOException {
        return (HttpsURLConnection) URI.create(origin + CONTEXT_CHAT).toURL().openConnection();
    }

    /** Only the requests of the engine, which hold nothing readable. */
    HttpsURLConnection sealedConnection(String path) throws IOException {
        if (!path.matches("/api/(auth/(vault|sharing)|v1/sealed)([/?][A-Za-z0-9_/?&=,-]*)?"))
            throw new Failure("INVALID");
        return (HttpsURLConnection) URI.create(origin + path).toURL().openConnection();
    }

    void startOver(Session session, String kid) throws IOException {
        if (!kid.matches("[A-Za-z0-9_-]{22}")) throw new Failure("INVALID");
        HttpsURLConnection http = sealedConnection("/api/auth/vault/start-over");
        try {
            String result = sealed(http, session, "POST", "{\"kid\":\"" + kid + "\"}");
            if (http.getResponseCode() == 204) return;
            for (String code : new String[]{"REAUTH_REQUIRED", "STEP_UP_REQUIRED", "VAULT_CONFLICT", "VAULT_MISSING"}) {
                if (result.contains("\"" + code + "\"")) throw new Failure(code);
            }
            throw new Failure("RESPONSE");
        } finally {
            http.disconnect();
        }
    }

    /** Answers the body, also of an error. */
    String sealed(HttpsURLConnection http, Session session, String method, String body) throws IOException {
        configure(http, session, false);
        http.setRequestProperty("X-Milestones-Owner", session.owner);
        http.setReadTimeout(60000);
        http.setRequestMethod(method);
        if (body != null) write(http, body.getBytes(StandardCharsets.UTF_8));
        int status = http.getResponseCode();
        if (status >= 300 && status < 400) throw new Failure("RESPONSE");
        try (InputStream input = answer(http).body()) {
            return input == null ? "" : read(input, 64 * 1024 * 1024, 300);
        }
    }

    /** Streams only opaque sealed attachment bodies through the engine's anonymous descriptor. */
    String sealedFile(HttpsURLConnection http, Session session, String method, String path,
            File file) throws IOException {
        String uuid = "[a-f0-9-]{36}";
        boolean upload = "POST".equals(method);
        if (!(upload && path.matches("/api/v1/sealed/spaces/" + uuid + "/files\\?accountHistory=" + uuid))
                && !("GET".equals(method) && path.matches("/api/v1/sealed/files/" + uuid))) {
            throw new Failure("INVALID");
        }
        String binary = "application/octet-stream";
        long limit = 513L * 1024 * 1024;
        configure(http, session, false);
        http.setRequestProperty("X-Milestones-Owner", session.owner);
        http.setReadTimeout(60000);
        http.setRequestMethod(method);
        if (upload) {
            long length = file.length();
            if (length <= 0 || length > limit) throw new Failure("INVALID_BACKUP");
            http.setDoOutput(true);
            http.setRequestProperty("Content-Type", binary);
            http.setFixedLengthStreamingMode(length);
            try (InputStream input = new FileInputStream(file);
                    OutputStream output = http.getOutputStream()) {
                copySealedFile(input, output, length);
            }
        } else {
            http.setRequestProperty("Accept", binary);
        }
        int status = http.getResponseCode();
        if (status >= 300 && status < 400) throw new Failure("RESPONSE");
        try (InputStream input = answer(http).body()) {
            if (!upload && status == 200) {
                if (input == null || !binary.equals(http.getContentType())) throw new Failure("RESPONSE");
                try (OutputStream output = new FileOutputStream(file)) {
                    if (copySealedFile(input, output, limit) == 0) throw new Failure("RESPONSE");
                }
                return "";
            }
            return input == null ? "" : read(input, 64 * 1024, 300);
        }
    }

    private static long copySealedFile(InputStream input, OutputStream output, long limit)
            throws IOException {
        byte[] buffer = new byte[64 * 1024];
        long total = 0;
        int count;
        while ((count = input.read(buffer)) != -1) {
            total += count;
            if (count == 0 || total > limit) throw new Failure("RESPONSE");
            output.write(buffer, 0, count);
        }
        return total;
    }

    private static Answer answer(HttpsURLConnection http) {
        return new Answer() {
            @Override
            public int status() throws IOException {
                return http.getResponseCode();
            }

            @Override
            public String header(String name) {
                return http.getHeaderField(name);
            }

            @Override
            public InputStream body() throws IOException {
                return status() >= 400 ? http.getErrorStream() : http.getInputStream();
            }
        };
    }

    private static void write(HttpsURLConnection http, byte[] bytes) throws IOException {
        http.setDoOutput(true);
        http.setRequestProperty("Content-Type", "application/json");
        http.setFixedLengthStreamingMode(bytes.length);
        try (OutputStream output = http.getOutputStream()) {
            output.write(bytes);
        }
    }

    HttpsURLConnection chatConnection(String project) throws IOException {
        URL target = project == null
                ? url(Route.AI_CHAT, null, 0)
                : URI.create(origin + "/api/v1/ai/projects/" + record(project) + "/chat").toURL();
        return (HttpsURLConnection) target.openConnection();
    }

    HttpsURLConnection goalChatConnection(String goal) throws IOException {
        URL target = URI.create(origin + "/api/v1/ai/goals/" + record(goal) + "/chat").toURL();
        return (HttpsURLConnection) target.openConnection();
    }

    HttpsURLConnection taskChatConnection(String project, String task) throws IOException {
        URL target = URI.create(origin + "/api/v1/ai/projects/" + record(project)
                + "/tasks/" + record(task) + "/chat").toURL();
        return (HttpsURLConnection) target.openConnection();
    }

    HttpsURLConnection viewChatConnection(String project, String view) throws IOException {
        URL target = URI.create(origin + "/api/v1/ai/projects/" + record(project)
                + "/views/" + record(view) + "/chat").toURL();
        return (HttpsURLConnection) target.openConnection();
    }

    String chat(HttpsURLConnection http, Session session, String body) throws IOException {
        boolean context = http.getURL().getPath().equals(CONTEXT_CHAT);
        byte[] bytes = body.getBytes(StandardCharsets.UTF_8);
        if (bytes.length > (context ? 32768 : 8192)) throw new Failure("INVALID");
        configure(http, session, true);
        http.setRequestMethod("POST");
        write(http, bytes);
        int status = http.getResponseCode();
        checkPlain(answer(http));
        if (status == 409) throw new Failure("PROVIDER_SETTINGS_CHANGED");
        if (status == 422) throw new Failure("PROJECT_ASSISTANT_EXCLUDED");
        if (status == 401 || status == 403) throw new Failure("DENIED");
        String type = http.getContentType();
        if (status != 200 || type == null || !"text/event-stream".equalsIgnoreCase(type.split(";", 2)[0].trim()))
            throw new Failure("RESPONSE");
        try (InputStream input = http.getInputStream()) {
            String frames = read(input, 512 * 1024, 65);
            session.check(origin, session.owner);
            return frames;
        }
    }

    /** The server does not take readable data of an account that was encrypted since. */
    private static void checkPlain(Answer answer) throws IOException {
        if (answer.status() != 409 && answer.status() != 422) return;
        try (InputStream error = answer.body()) {
            if (error != null && read(error, 32768).contains("\"ACCOUNT_ENCRYPTED\""))
                throw new Failure("LOCKED");
        }
    }

    private Reply send(URL target, Route route, Session session, String body, String condition)
            throws IOException {
        String method = route == Route.END_SESSION ? "DELETE" : body == null ? "GET" : patchRoute(route) ? "PATCH"
                : route == Route.DATES || route == Route.AI_PROJECT_PRIVACY ? "PUT" : "POST";
        if (session != null && session.device != null && route.planning()) {
            session.check(origin, session.owner);
            Answer answer = session.device.request(method, target.getFile(), condition, body);
            return reply(answer, route, session, condition);
        }
        HttpsURLConnection http = (HttpsURLConnection) target.openConnection();
        try {
            configure(http, session, false);
            if (route == Route.END_SESSION) http.setRequestMethod(method);
            if (route.password()) http.setRequestProperty("X-Milestones-Owner", session.owner);
            if (body != null) {
                http.setRequestMethod(method);
                if (condition != null) http.setRequestProperty("If-Match", condition);
                write(http, body.getBytes(StandardCharsets.UTF_8));
            }
            return reply(answer(http), route, session, condition);
        } finally {
            http.disconnect();
        }
    }

    private Reply reply(Answer answer, Route route, Session session, String condition) throws IOException {
        int status = answer.status();
        if (route.password() && status >= 400) passwordFailure(answer);
        if (status == 401 || status == 403)
            throw new Failure(session == null ? "CREDENTIALS" : "DENIED");
        boolean noContent = route == Route.LOGOUT || route == Route.AI_SAVE_REPLY
                || route == Route.AI_CLEAR_HISTORY || route == Route.END_SESSION || route == Route.END_OTHER_SESSIONS;
        if (noContent && status == 204) return new Reply("", null, null);
        if (route == Route.SESSIONS && status == 404) throw new Failure("SESSIONS_UNAVAILABLE");
        if (route == Route.VAULT && status == 404) throw new Failure("VAULT_MISSING");
        if (route == Route.END_SESSION && status == 404) throw new Failure("MISSING");
        if (route.planning()) checkPlain(answer);
        boolean created = creation(route);
        boolean details = patchRoute(route) || created || viewRoute(route)
                || route == Route.TIME_LINKS || route == Route.IMPORTED_TIME;
        if (details && status == 404) throw new Failure("MISSING");
        if (condition != null && (status == 409 || status == 412)) throw new Failure("CONFLICT");
        if (route == Route.FINISH && status == 202) throw new Failure("MFA");
        if (route == Route.SEARCH && status == 400) throw new Failure("QUERY");
        if (status == 429) {
            if (route == Route.START || route == Route.FINISH) {
                try (InputStream input = answer.body()) {
                    if (input != null && read(input, 32768).contains("\"ACCOUNT_LOCKED\""))
                        throw new Failure("ACCOUNT_LOCKED");
                }
            }
            throw new Failure("RATE");
        }
        if (status != (created ? 201 : 200) || noContent) throw new Failure("RESPONSE");
        if (route == Route.PROJECTS || route == Route.GOALS || route == Route.OPEN_TASKS)
            session.check(origin, answer.header("X-Milestones-Owner"));
        boolean ordered = route == Route.CARDS || route == Route.ROADMAP || route == Route.TABLE;
        boolean large = page(route) || route == Route.SELECTED_TASKS || route == Route.GOAL || route == Route.PROJECT
                || route == Route.VIEWS || route == Route.IMPORTED_TIME || route == Route.SESSIONS || ordered;
        boolean smallView = route == Route.AGGREGATES || route == Route.ITERATION_PROGRESS;
        String header = ordered || route == Route.DATES || smallView ? "X-View-Revision" : "ETag";
        try (InputStream input = answer.body()) {
            int limit = large ? 2 * 1024 * 1024 : route == Route.AI_HISTORY ? 1024 * 1024
                    : (details && !smallView) || route == Route.VAULT ? 128 * 1024 : 32768;
            if (route == Route.TASK && session.device != null) limit = MAX_DETAIL_JSON_BYTES;
            return new Reply(read(input, limit), details ? answer.header(header) : null,
                    created ? answer.header("Location") : null);
        }
    }

    private static void passwordFailure(Answer answer) throws IOException {
        if (answer.status() == 404) throw new Failure("PASSWORD_CHANGE_UNAVAILABLE");
        if (answer.status() == 412) throw new Failure("STALE");
        try (InputStream input = answer.body()) {
            if (input == null) return;
            String error = read(input, 32768);
            for (String code : new String[]{"STEP_UP_REQUIRED", "MFA_ENROLLMENT_REQUIRED",
                    "PASSWORD_PROVIDER_MANAGED", "PASSWORD_VAULT_PRESENT", "PASSWORD_CHANGE_UNAVAILABLE",
                    "ACCOUNT_CHANGE_BUSY"}) {
                if (error.contains("\"" + code + "\"")) throw new Failure(code);
            }
            if (error.contains("\"VALIDATION_ERROR\"")) throw new Failure("PASSWORD_INPUT");
        }
    }

    static String read(InputStream input, int limit) throws IOException {
        return read(input, limit, 10);
    }

    private static String read(InputStream input, int limit, int seconds) throws IOException {
        long start = System.nanoTime();
        ByteArrayOutputStream output = new ByteArrayOutputStream();
        byte[] buffer = new byte[8192];
        int count;
        while ((count = input.read(buffer)) != -1) {
            if (count > limit - output.size() || System.nanoTime() - start > TimeUnit.SECONDS.toNanos(seconds))
                throw new Failure("RESPONSE");
            output.write(buffer, 0, count);
        }
        return output.toString("UTF-8");
    }
}
