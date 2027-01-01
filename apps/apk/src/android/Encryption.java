package app.milestones;

import android.system.ErrnoException;
import android.system.Os;
import android.system.OsConstants;
import app.tauri.plugin.Invoke;
import app.tauri.plugin.JSObject;
import java.io.File;
import java.io.FileDescriptor;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.HashSet;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONObject;

/** Keeps the device's vault memory and optionally its current key. Runs on the session queue. */
final class Encryption {
    private static final Engine engine = new Engine();
    private final Memory memory;
    private final Sealed keys;
    private final File records;
    private String observedStartOver;

    Encryption(File directory) {
        memory = new Memory(new File(directory, "vault-memory"), Encryption::syncDirectory);
        keys = new Sealed(new File(directory, "keys"), "milestones.encryption");
        records = new File(directory, "records");
    }

    private static void syncDirectory(File directory) throws IOException {
        try {
            FileDescriptor fd = Os.open(directory.getPath(), OsConstants.O_RDONLY, 0);
            try {
                Os.fsync(fd);
            } finally {
                Os.close(fd);
            }
        } catch (ErrnoException error) {
            throw new IOException("Could not sync vault memory", error);
        }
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

    void remember(Invoke invoke) {
        engine.remember(invoke, memory);
    }

    Server.Device device(Session session) {
        return engine.serves(session) ? engine : Server.LOCKED;
    }

    private Engine unlocked(Session session) throws Server.Failure {
        if (!engine.serves(session)) throw new Server.Failure("LOCKED");
        return engine;
    }

    private static String context(Session session) {
        return session.origin + "\n" + session.owner + "\n" + session.login;
    }

    private static JSObject state(String state) {
        return new JSObject().put("state", state);
    }

    private JSObject unlocked() throws Exception {
        JSONObject settings = engine.vaultSettings();
        return state("unlocked").put("stay", keys.exists())
                .put("access", settings.getString("access"))
                .put("renewing", settings.getBoolean("renewing"));
    }

    private JSObject startedOver(Session session) throws Exception {
        lock();
        keys.clear();
        observedStartOver = context(session);
        return state("started_over");
    }

    JSObject state(Server server, Session session, JSONObject user) throws Exception {
        if (engine.serves(session)) {
            try {
                return unlocked();
            } catch (Server.Failure failure) {
                if ("ENCRYPTION_STARTED_OVER".equals(failure.code)) return startedOver(session);
                if (!"LOCKED".equals(failure.code)) throw failure;
            }
        }
        JSONObject secret = null;
        String old = null;
        if (keys.exists()) {
            try {
                old = new String(keys.read(context(session)), StandardCharsets.UTF_8);
                secret = new JSONObject().put("kind", "kept").put("keys", old);
            } catch (Exception unavailable) {
                keys.clear();
            }
        }
        try {
            open(server, session, user, null, secret, false);
            if (old != null && !old.equals(engine.keys())) stay(session, true);
            return unlocked();
        } catch (Server.Failure failure) {
            if ("ENCRYPTION_STARTED_OVER".equals(failure.code)) return startedOver(session);
            if (!failure.code.matches("ENCRYPTION_LOCKED|ENCRYPTION_ROLLBACK|ONLY_MY_DEVICES|"
                    + "ENCRYPTION_UNPROVEN|SERVER_KEY_LOST|VAULT_CLOSED")) throw failure;
            boolean unproven = "ENCRYPTION_UNPROVEN".equals(failure.code);
            JSONObject vault;
            try {
                vault = vault(server, session);
            } catch (Server.Failure missing) {
                if (unproven && "VAULT_MISSING".equals(missing.code)) return state("unproven");
                throw missing;
            }
            Set<String> ways = new HashSet<>();
            JSONArray slots = vault.getJSONArray("slots");
            for (int i = 0; i < slots.length(); i++) {
                JSONObject slot = slots.getJSONObject(i);
                String kind = slot.getString("kind");
                if ("server".equals(kind)) {
                    if (unproven) return state("unproven");
                } else if (!slot.optBoolean("stale")) {
                    ways.add(kind);
                }
            }
            return state("locked").put("ways", new JSONArray(ways))
                    .put("rollback", unproven || "ENCRYPTION_ROLLBACK".equals(failure.code))
                    .put("keyLost", "SERVER_KEY_LOST".equals(failure.code))
                    .put("kid", vault.getString("kid")).put("epoch", vault.getLong("epoch"));
        }
    }

    private static JSONObject vault(Server server, Session session) throws Exception {
        return new JSONObject(server.request(Server.Route.VAULT, session, null, null, 0)).getJSONObject("data");
    }

    private void open(Server server, Session session, JSONObject user, JSONObject vault, JSONObject secret,
                      boolean reviewRestore) throws Exception {
        String place = engine.memoryPlace(session);
        String seen = memory.seen(place);
        JSONObject account = new JSONObject().put("id", session.owner)
                .put("name", user.getString("displayName")).put("username", user.getString("username"));
        engine.open(server, session, place, new JSONObject()
                .put("server", session.origin).put("place", place)
                .put("account", account).put("vault", vault).put("secret", secret)
                .put("reviewRestore", reviewRestore)
                .put("seen", seen == null ? JSONObject.NULL : new JSONObject(seen)));
    }

    void unlock(Server server, Session session, JSONObject user, JSONObject secret, boolean stay,
                String reviewedKey, long reviewedEpoch) throws Exception {
        JSONObject vault = vault(server, session);
        if (reviewedKey != null && (!vault.getString("kid").equals(reviewedKey)
                || vault.getLong("epoch") != reviewedEpoch))
            throw new Server.Failure("ENCRYPTION_ROLLBACK");
        open(server, session, user, vault, secret, reviewedKey != null);
        stay(session, stay);
    }

    /** Only after the person confirms that the account already started over. */
    void acknowledgeStartOver(Session session) throws Exception {
        if (!context(session).equals(observedStartOver)) throw new Server.Failure("STALE");
        lock();
        keys.clear();
        memory.forget(engine.memoryPlace(session));
    }

    void startOver(Server server, Session session, String kid) throws Exception {
        server.startOver(session, kid);
        observedStartOver = context(session);
        acknowledgeStartOver(session);
    }

    void stay(Session session, boolean stay) throws Exception {
        if (stay) keys.write(context(session), unlocked(session).keys().getBytes(StandardCharsets.UTF_8));
        else keys.clear();
    }

    String newRecoveryKey(Session session) throws Exception {
        unlocked(session);
        return engine.newRecoveryKey();
    }

    void onlyMyDevices(Session session, String key, String passphrase) throws Exception {
        unlocked(session).onlyMyDevices(key, passphrase);
        stay(session, true);
    }

    void openToServer(Session session) throws Exception {
        unlocked(session).openToServer();
    }

    void restoreServerKey(Session session) throws Exception {
        unlocked(session).restoreServerKey();
    }

    void updatePasswordSlot(Session session, String exportKey) throws Exception {
        unlocked(session).updatePasswordSlot(exportKey);
    }

    /** Reads what other devices changed. The next update tries again after a failure. */
    void sync(Session session) {
        try {
            unlocked(session).sync();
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

    /** Sign-out clears session keys and records. The vault memory is stored separately. */
    void clear() throws Exception {
        lock();
        delete(records);
        keys.clear();
    }

    private static void delete(File file) throws IOException {
        File[] children = file.listFiles();
        if (children != null) for (File child : children) delete(child);
        if (file.exists() && !file.delete()) throw new IOException();
    }

    void lock() {
        observedStartOver = null;
        engine.close();
    }
}
