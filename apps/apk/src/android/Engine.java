package app.milestones;

import app.tauri.plugin.Invoke;
import app.tauri.plugin.JSObject;
import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import javax.net.ssl.HttpsURLConnection;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * The unlocked account, which `src/engine.rs` holds. That side fetches one request after the other
 * and sends its own requests to the server through here.
 */
final class Engine implements Backup.Device {
    private static final long TIMEOUT = TimeUnit.MINUTES.toNanos(5);
    /** The device has to be unlocked again, or encryption is off now. */
    private static final List<String> LOCKING = Arrays.asList(
            "ENCRYPTION_LOCKED", "ENCRYPTION_OFF", "ENCRYPTION_ROLLBACK", "ACCOUNT_NOT_ENCRYPTED");
    // Not the session queue, which waits for the engine while it sends.
    private final ThreadPoolExecutor transport = new ThreadPoolExecutor(
            1, 1, 0L, TimeUnit.MILLISECONDS, new LinkedBlockingQueue<>());
    private final Object turn = new Object();
    private Invoke idle;
    private CompletableFuture<JSONObject> asked;
    private volatile Server server;
    private volatile Session session;
    private volatile HttpsURLConnection connection;
    /** The keys of the account while it is unlocked. */
    private volatile String keys;

    /** The engine is ready, and brings the answer to the request before. */
    synchronized void next(Invoke invoke) {
        JSONObject answer = invoke.getArgs().optJSONObject("answer");
        if (asked != null && answer != null) asked.complete(answer);
        asked = null;
        idle = invoke;
        notifyAll();
    }

    private static long left(long end) throws Server.Failure {
        long left = TimeUnit.NANOSECONDS.toMillis(end - System.nanoTime());
        if (left <= 0) throw new Server.Failure("UNAVAILABLE");
        return left;
    }

    private JSONObject ask(String name, Object args) throws Exception {
        synchronized (turn) {
            long end = System.nanoTime() + TIMEOUT;
            CompletableFuture<JSONObject> answer = new CompletableFuture<>();
            Invoke ready;
            synchronized (this) {
                while (idle == null) wait(left(end));
                ready = idle;
                idle = null;
                asked = answer;
            }
            ready.resolve(new JSObject().put("name", name).put("args", args));
            try {
                return answer.get(left(end), TimeUnit.MILLISECONDS);
            } catch (TimeoutException late) {
                synchronized (this) {
                    if (asked == answer) asked = null;
                }
                throw new Server.Failure("UNAVAILABLE");
            }
        }
    }

    private static Object value(JSONObject answer) throws Exception {
        if (!answer.has("code")) return answer.get("value");
        String code = answer.getString("code");
        throw new Server.Failure(code.matches("[A-Z_]{1,64}") ? code : "UNAVAILABLE");
    }

    private Server.Failure failure(String code) {
        if (!LOCKING.contains(code)) return new Server.Failure(code);
        close();
        return new Server.Failure("LOCKED");
    }

    private Object call(String name, Object args) throws Server.Failure {
        if (keys == null) throw new Server.Failure("LOCKED");
        try {
            return value(ask(name, args));
        } catch (Server.Failure failure) {
            throw failure(failure.code);
        } catch (Exception unavailable) {
            throw new Server.Failure("UNAVAILABLE");
        }
    }

    /** Unlocks an account in place of the one before. Answers what to remember of it. */
    String open(Server server, Session session, JSONObject args) throws Exception {
        close();
        this.server = server;
        this.session = session;
        try {
            JSONObject opened = (JSONObject) value(ask("open", args));
            String seen = opened.getJSONObject("seen").toString();
            keys = opened.getString("keys");
            return seen;
        } finally {
            if (keys == null) this.session = null;
        }
    }

    /** Whether it has the account unlocked. From then on, it sends with this session. */
    boolean serves(Session current) {
        Session last = session;
        if (keys == null || last == null || !last.origin.equals(current.origin)
                || !last.owner.equals(current.owner)) return false;
        session = current;
        return true;
    }

    String keys() throws Server.Failure {
        String kept = keys;
        if (kept == null) throw new Server.Failure("LOCKED");
        return kept;
    }

    /** Forgets the keys and everything that was read. */
    void close() {
        boolean opened = keys != null;
        session = null;
        keys = null;
        HttpsURLConnection sending = connection;
        if (sending != null) sending.disconnect();
        if (!opened) return;
        try {
            ask("close", JSONObject.NULL);
        } catch (Exception unavailable) {
            // Without the keys here, nothing asks it any more.
        }
    }

    String sync() throws Server.Failure {
        return call("sync", JSONObject.NULL).toString();
    }

    JSONArray problems() throws Server.Failure {
        return (JSONArray) call("problems", JSONObject.NULL);
    }

    Object keyOf(String account) throws Exception {
        return call("keyOf", new JSONObject().put("account", account));
    }

    void acceptKey(JSONObject args) throws Server.Failure {
        call("acceptKey", args);
    }

    public String backup(Session expected, String name, Backup.Archive archive, String selection,
            String password, String replacement, String transfer) throws Exception {
        BackupDocument.Archive file = (BackupDocument.Archive) archive;
        JSONObject args = new JSONObject().put("password", password)
                .put("replacement", replacement).put("transfer", transfer);
        if (selection != null) args.put("selection", new JSONObject(selection));
        synchronized (turn) {
            Session latest = session();
            if (!latest.origin.equals(expected.origin) || !latest.owner.equals(expected.owner)
                    || !latest.token.equals(expected.token)) throw new Server.Failure("STALE");
            return call(name, args.put("owner", expected.owner).put("file", file.file.getFd())).toString();
        }
    }

    @Override
    public Server.Answer request(String method, String path, String condition, String body)
            throws Server.Failure {
        try {
            JSONArray headers = new JSONArray();
            if (condition != null) headers.put(new JSONArray().put("if-match").put(condition));
            JSONObject reply = (JSONObject) call("request", new JSONObject()
                    .put("method", method).put("path", path).put("headers", headers)
                    .put("body", body == null ? JSONObject.NULL : body));
            int status = reply.getInt("status");
            String text = reply.getString("body");
            if (status >= 400) {
                String code = new JSONObject(text).optString("code");
                if (LOCKING.contains(code)) throw failure(code);
                if ("OFFLINE".equals(code) || "ENCRYPTION_FAILED".equals(code))
                    throw new Server.Failure("UNAVAILABLE");
            }
            Map<String, String> fields = new HashMap<>();
            JSONArray pairs = reply.getJSONArray("headers");
            for (int i = 0; i < pairs.length(); i++) {
                JSONArray pair = pairs.getJSONArray(i);
                fields.put(pair.getString(0).toLowerCase(Locale.ROOT), pair.getString(1));
            }
            fields.put("x-milestones-owner", session().owner);
            return new Server.Answer() {
                @Override
                public int status() {
                    return status;
                }

                @Override
                public String header(String name) {
                    return fields.get(name.toLowerCase(Locale.ROOT));
                }

                @Override
                public InputStream body() {
                    return new ByteArrayInputStream(text.getBytes(StandardCharsets.UTF_8));
                }
            };
        } catch (Server.Failure failure) {
            throw failure;
        } catch (Exception invalid) {
            throw new Server.Failure("RESPONSE");
        }
    }

    private Session session() throws Server.Failure {
        Session current = session;
        if (current == null) throw new Server.Failure("LOCKED");
        return current;
    }

    @Override
    public String chat(String path, String body) throws Server.Failure {
        try {
            JSONObject asked = (JSONObject) call("chat", new JSONObject().put("path", path).put("body", body));
            if (!Server.CONTEXT_CHAT.equals(asked.get("path"))) throw new Server.Failure("RESPONSE");
            return asked.getString("body");
        } catch (Server.Failure failure) {
            throw failure;
        } catch (Exception invalid) {
            throw new Server.Failure("RESPONSE");
        }
    }

    /** Sends a request of the engine with the session of the account. */
    void send(Invoke invoke) {
        transport.execute(() -> {
            try {
                JSONObject args = invoke.getArgs();
                HttpsURLConnection http = server.sealedConnection(args.getString("path"));
                connection = http;
                try {
                    String method = args.getString("method");
                    String text;
                    if (args.isNull("file")) {
                        text = server.sealed(http, session(), method,
                                args.isNull("body") ? null : args.getString("body"));
                    } else {
                        File file = new File("/proc/self/fd/" + args.getInt("file"));
                        text = server.sealedFile(http, session(), method, args.getString("path"), file);
                    }
                    invoke.resolve(new JSObject().put("status", http.getResponseCode()).put("body", text));
                } finally {
                    connection = null;
                    http.disconnect();
                }
            } catch (Exception unavailable) {
                invoke.reject("Request failed", "UNAVAILABLE");
            }
        });
    }
}
