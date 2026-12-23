package app.milestones;

import app.tauri.plugin.Invoke;
import app.tauri.plugin.JSObject;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.HashSet;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONObject;

/** Whether the account is encrypted, and what unlocks it. Runs on the session queue. */
final class Encryption {
    private static final Engine engine = new Engine();
    private final Memory memory;
    private final Sealed keys;
    private final File records;

    Encryption(File directory) {
        memory = new Memory(new File(directory, "encrypted"));
        keys = new Sealed(new File(directory, "keys"), "milestones.encryption");
        records = new File(directory, "records");
    }

    void start(Invoke invoke) {
        invoke.resolve(new JSObject().put("folder", records.getPath()));
    }

    void next(Invoke invoke) {
        engine.next(invoke);
    }

    void send(Invoke invoke) {
        engine.send(invoke);
    }

    /** What answers for the account, or null for the server. */
    Server.Device device(Session session) throws IOException {
        if (engine.serves(session)) return engine;
        return memory.knows(session.origin, session.owner) ? Server.LOCKED : null;
    }

    private Engine unlocked(Session session) throws Server.Failure {
        if (!engine.serves(session)) throw new Server.Failure("LOCKED");
        return engine;
    }

    private static String context(Session session) {
        return session.origin + "\n" + session.owner;
    }

    private static JSObject state(String state) {
        return new JSObject().put("state", state);
    }

    private JSObject unlocked() {
        return state("unlocked").put("stay", keys.exists());
    }

    /** `typed` is the name that the person signed in with, or null. */
    JSObject state(Server server, Session session, JSONObject user, String typed) throws Exception {
        String origin = session.origin;
        String name = Memory.name(user.getString("username"));
        Set<String> names = new HashSet<>();
        names.add(name);
        if (typed != null) names.add(typed);
        memory.meet(origin, session.owner, names);
        if (engine.serves(session)) return unlocked();

        JSONObject status = data(server, session, Server.Route.SEALED);
        if (!status.getBoolean("encrypted"))
            return state(memory.knows(origin, session.owner) ? "off" : "none");
        memory.remember(origin, session.owner, typed == null ? name : typed);
        JSONObject vault = data(server, session, Server.Route.VAULT);
        if (keys.exists()) {
            try {
                String kept = new String(keys.read(context(session)), StandardCharsets.UTF_8);
                open(server, session, user, vault, new JSONObject().put("kind", "kept").put("keys", kept));
                return unlocked();
            } catch (Exception replaced) {
                // The person unlocks it with something else, and hears then what is wrong.
            }
        }
        Set<String> ways = new HashSet<>();
        JSONArray slots = vault.getJSONArray("slots");
        for (int i = 0; i < slots.length(); i++) {
            JSONObject slot = slots.getJSONObject(i);
            if (!slot.optBoolean("stale")) ways.add(slot.getString("kind"));
        }
        return state("locked").put("ways", new JSONArray(ways));
    }

    private static JSONObject data(Server server, Session session, Server.Route route) throws Exception {
        return new JSONObject(server.request(route, session, null, null, 0)).getJSONObject("data");
    }

    private void open(Server server, Session session, JSONObject user, JSONObject vault, JSONObject secret)
            throws Exception {
        String seen = memory.seen(session.origin, session.owner);
        JSONObject account = new JSONObject().put("id", session.owner)
                .put("name", user.getString("displayName")).put("username", user.getString("username"));
        String latest = engine.open(server, session, new JSONObject()
                .put("account", account).put("vault", vault).put("secret", secret)
                .put("seen", seen == null ? JSONObject.NULL : new JSONObject(seen)));
        memory.see(session.origin, session.owner, latest);
    }

    void unlock(Server server, Session session, JSONObject user, JSONObject secret, boolean stay)
            throws Exception {
        memory.remember(session.origin, session.owner, Memory.name(user.getString("username")));
        try {
            open(server, session, user, data(server, session, Server.Route.VAULT), secret);
        } catch (Server.Failure failure) {
            // The server changed its mind, so ask again whether encryption is off.
            throw "ACCOUNT_NOT_ENCRYPTED".equals(failure.code) ? new Server.Failure("LOCKED") : failure;
        }
        stay(session, stay);
    }

    /** Whether the next start of the app unlocks the account without asking. */
    void stay(Session session, boolean stay) throws Exception {
        if (stay) keys.write(context(session), unlocked(session).keys().getBytes(StandardCharsets.UTF_8));
        else keys.clear();
    }

    /** Reads what other devices changed. The next change of the server tries again after a failure. */
    void sync(Session session) {
        try {
            memory.see(session.origin, session.owner, unlocked(session).sync());
        } catch (IOException unavailable) {
            // A device that locked itself refuses the next request.
        }
    }

    JSONArray problems(Session session) throws Exception {
        return unlocked(session).problems();
    }

    Object keyOf(Session session, String account) throws Exception {
        return unlocked(session).keyOf(account);
    }

    void acceptKey(Session session, JSONObject args) throws Exception {
        unlocked(session).acceptKey(args);
    }

    /** Only when the person says that encryption is off. */
    void off(Session session) throws Exception {
        clear();
        memory.forget(session.origin, session.owner);
    }

    /** Only when the person says that the server was restored from a backup. */
    void restored(Session session) throws IOException {
        memory.see(session.origin, session.owner, "");
    }

    /** Forgets what is in memory. Kept keys unlock the account again. */
    void lock() {
        engine.close();
    }

    /** Removes everything of the account from the phone, except that it is encrypted. */
    void clear() throws Exception {
        engine.close();
        delete(records);
        keys.clear();
    }

    private static void delete(File file) throws IOException {
        File[] children = file.listFiles();
        if (children != null) for (File child : children) delete(child);
        if (file.exists() && !file.delete()) throw new IOException();
    }
}
