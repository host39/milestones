package app.milestones;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.DocumentsContract;
import androidx.activity.result.ActivityResult;
import androidx.appcompat.app.AppCompatActivity;
import app.tauri.annotation.ActivityCallback;
import app.tauri.annotation.Command;
import app.tauri.annotation.InvokeArg;
import app.tauri.annotation.TauriPlugin;
import app.tauri.plugin.Channel;
import app.tauri.plugin.Invoke;
import app.tauri.plugin.JSObject;
import app.tauri.plugin.Plugin;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.SynchronousQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import javax.net.ssl.HttpsURLConnection;
import org.json.JSONArray;
import org.json.JSONObject;

@TauriPlugin
public final class ReaderPlugin extends Plugin {
    // All activities share one ordered queue. Sign-out invalidates even a half-finished login.
    private static final ThreadPoolExecutor queue = new ThreadPoolExecutor(
            1, 1, 0L, TimeUnit.MILLISECONDS, new ArrayBlockingQueue<>(8));
    private static final ThreadPoolExecutor files = new ThreadPoolExecutor(
            1, 1, 0L, TimeUnit.MILLISECONDS, new SynchronousQueue<>());
    private static final ThreadPoolExecutor assistant = new ThreadPoolExecutor(
            1, 1, 0L, TimeUnit.MILLISECONDS, new SynchronousQueue<>());
    private static String pending;
    /** The name that the person typed to sign in, unless they signed in another way. */
    private static String typed;
    private AssistantCall activeAssistant;
    private OidcLogin oidcLogin;
    private long signInRevision;
    private final Handler main = new Handler(Looper.getMainLooper());

    private static final class AssistantCall {
        final String id;
        final HttpsURLConnection connection;

        AssistantCall(String id, HttpsURLConnection connection) {
            this.id = id;
            this.connection = connection;
        }
    }
    private Backup picker;
    private long request;
    private final SessionStore store;
    private final Encryption encryption;
    private volatile Channel channel;
    private volatile boolean paused;
    private volatile long lifecycle;

    @InvokeArg
    public static final class Binding {
        public Channel events;
    }

    @Command
    public void bind(Invoke invoke) {
        try {
            if (!text(invoke.getArgs(), "events", 32).matches("__CHANNEL__:[0-9]{1,10}"))
                throw new Server.Failure("INVALID");
            channel = ReaderChannels.bind(invoke);
            invoke.resolve();
        } catch (Exception invalid) {
            invoke.reject("Invalid channel", "INVALID");
        }
    }

    @Override
    public void onStop(AppCompatActivity activity) {
        paused = true;
        lifecycle++;
        finishAssistant(null);
        Changes.stop(null);
    }

    @Override
    public void onDestroy(AppCompatActivity activity) {
        picker = null;
        Backup.reset();
        channel = null;
        cancelOidc();
        finishAssistant(null);
        Changes.stop(null);
    }

    @Override
    public void onResume(AppCompatActivity activity) {
        paused = false;
    }

    @Command
    public void watch(Invoke invoke) {
        long started = lifecycle;
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            String generation = text(args, "generation", 36);
            Channel events = channel;
            if (events == null || !generation.matches("[0-9a-f-]{36}")) throw new Server.Failure("INVALID");
            synchronized (Changes.class) {
                if (paused || started != lifecycle) throw new Server.Failure("BUSY");
                Changes.start(server, session, generation,
                        cursor -> {
                            if (session.device != null) encryption.sync(session);
                            events.send(new JSObject().put("generation", generation).put("cursor", cursor));
                        },
                        code -> events.send(new JSObject().put("generation", generation).put("code", code)));
            }
            return new JSObject();
        });
    }

    @Command
    public void stop(Invoke invoke) {
        run(invoke, args -> {
            Changes.stop(text(args, "generation", 36));
            return new JSObject();
        });
    }

    public ReaderPlugin(Activity activity) {
        super(activity);
        store = new SessionStore(activity.getNoBackupFilesDir());
        encryption = new Encryption(activity.getNoBackupFilesDir());
    }

    // Only `src/engine.rs` calls these three. No capability gives them to the web view.
    @Command
    public void engineStart(Invoke invoke) {
        encryption.start(invoke);
    }

    @Command
    public void engineNext(Invoke invoke) {
        encryption.next(invoke);
    }

    @Command
    public void engineSend(Invoke invoke) {
        encryption.send(invoke);
    }

    @Command
    public void engineRemember(Invoke invoke) {
        encryption.remember(invoke);
    }

    @Command
    public void ai_provider(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session current = session(server, args);
            JSONObject response = new JSONObject(server.request(Server.Route.AI_PROVIDER, current, null, null, 0));
            return new JSObject().put("data", response.get("data"));
        });
    }

    @Command
    public void ai_history(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session current = session(server, args);
            JSONObject response = new JSONObject(server.request(Server.Route.AI_HISTORY, current, null, null, 0));
            return new JSObject().put("data", response.getJSONArray("data"));
        });
    }

    @Command
    public void ai_save_reply(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session current = session(server, args);
            JSONObject body = new JSONObject()
                    .put("id", text(args, "id", 36))
                    .put("prompt", text(args, "prompt", 4096))
                    .put("reply", text(args, "reply", 16000));
            server.request(Server.Route.AI_SAVE_REPLY, current, body.toString(), null, 0);
            return new JSObject();
        });
    }

    @Command
    public void ai_clear_history(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session current = session(server, args);
            server.request(Server.Route.AI_CLEAR_HISTORY, current, "{}", null, 0);
            return new JSObject();
        });
    }

    @Command
    public void ai_project_privacy(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session current = session(server, args);
            String project = text(args, "projectId", 36);
            Boolean excluded = null;
            if (args.has("excluded")) {
                Object value = args.get("excluded");
                if (!(value instanceof Boolean)) throw new Server.Failure("INVALID");
                excluded = (Boolean) value;
            }
            JSONObject response = new JSONObject(server.assistantPrivacy(current, project, excluded));
            return new JSObject().put("data", response.getJSONObject("data"));
        });
    }

    @Command
    public void ai_chat(Invoke invoke) {
        chat(invoke, ChatScope.PROJECT);
    }

    @Command
    public void ai_goal_chat(Invoke invoke) {
        chat(invoke, ChatScope.GOAL);
    }

    @Command
    public void ai_task_chat(Invoke invoke) {
        chat(invoke, ChatScope.TASK);
    }

    @Command
    public void ai_view_chat(Invoke invoke) {
        chat(invoke, ChatScope.VIEW);
    }

    private enum ChatScope {
        PROJECT("sendProjectData"), GOAL("sendGoalData"), TASK("sendTaskData"), VIEW("sendViewData");

        final String consent;

        ChatScope(String consent) {
            this.consent = consent;
        }

        String request(JSONObject args, JSONObject turn) throws Exception {
            if ((this == GOAL && args.has("projectId"))
                    || (this != GOAL && args.has("goalId"))
                    || (this != TASK && args.has("taskId"))
                    || (this != VIEW && args.has("viewId"))
                    || args.has("parentTaskId") || args.has("subtaskId")) throw new Server.Failure("INVALID");
            for (ChatScope scope : values()) {
                if (scope != this && args.has(scope.consent)) throw new Server.Failure("INVALID");
            }
            boolean scoped = this != PROJECT || args.has("projectId");
            if (scoped != Boolean.TRUE.equals(args.opt(consent))) throw new Server.Failure("INVALID");
            return scoped ? new JSONObject().put("turn", turn).put(consent, true).toString() : turn.toString();
        }

        HttpsURLConnection connection(Server server, JSONObject args) throws Exception {
            switch (this) {
                case VIEW:
                    return server.viewChatConnection(text(args, "projectId", 36), text(args, "viewId", 36));
                case TASK:
                    return server.taskChatConnection(text(args, "projectId", 36), text(args, "taskId", 36));
                case GOAL:
                    return server.goalChatConnection(text(args, "goalId", 36));
                default:
                    return server.chatConnection(args.has("projectId") ? text(args, "projectId", 36) : null);
            }
        }
    }

    private void chat(Invoke invoke, ChatScope scope) {
        long started = lifecycle;
        run(invoke, args -> {
            Server server = selected(args);
            Session current = session(server, args);
            String id = text(args, "id", 36);
            if (!java.util.UUID.fromString(id).toString().equals(id)
                    || !Boolean.TRUE.equals(args.get("sendPrompt"))) throw new Server.Failure("INVALID");
            JSONObject turn = new JSONObject()
                    .put("prompt", text(args, "prompt", 4096))
                    .put("model", text(args, "model", 128))
                    .put("destination", text(args, "destination", 512))
                    .put("sendPrompt", true);
            String request = scope.request(args, turn);
            HttpsURLConnection about = scope.connection(server, args);
            boolean sealed = current.device != null && args.has(scope.consent);
            String body = sealed ? current.device.chat(about.getURL().getPath(), request) : request;
            synchronized (this) {
                if (paused || started != lifecycle || activeAssistant != null) throw new Server.Failure("BUSY");
                activeAssistant = new AssistantCall(id, sealed ? server.contextChatConnection() : about);
            }
            try {
                assistant.execute(() -> completeAssistant(invoke, server, current, id, body));
            } catch (RejectedExecutionException busy) {
                finishAssistant(id);
                throw new Server.Failure("BUSY");
            }
            return null;
        });
    }

    @Command
    public void ai_cancel(Invoke invoke) {
        run(invoke, args -> {
            session(selected(args), args);
            finishAssistant(text(args, "id", 36));
            return new JSObject();
        });
    }

    private void completeAssistant(Invoke invoke, Server server, Session current, String id, String body) {
        AssistantCall call;
        synchronized (this) {
            call = activeAssistant;
        }
        if (call == null || !id.equals(call.id)) {
            invoke.reject("Request cancelled", "CANCELLED");
            return;
        }
        try {
            String frames = server.chat(call.connection, current, body);
            synchronized (this) {
                if (activeAssistant != call) throw new Server.Failure("CANCELLED");
                invoke.resolve(new JSObject().put("frames", frames));
            }
        } catch (Server.Failure failure) {
            invoke.reject("Request failed", failure.code);
        } catch (Exception unavailable) {
            invoke.reject("Request failed", "UNAVAILABLE");
        } finally {
            finishAssistant(id);
        }
    }

    private void finishAssistant(String id) {
        AssistantCall call;
        synchronized (this) {
            call = activeAssistant;
            if (call == null || (id != null && !id.equals(call.id))) return;
            activeAssistant = null;
        }
        call.connection.disconnect();
    }

    private interface Action {
        JSObject run(JSONObject args) throws Exception;
    }

    private boolean run(Invoke invoke, Action action) {
        try {
            queue.execute(() -> {
                try {
                    // Sign-in and document commands can complete through an activity result.
                    JSObject result = action.run(invoke.getArgs());
                    if (result != null) invoke.resolve(result);
                } catch (Server.Failure failure) {
                    if ("DENIED".equals(failure.code)) {
                        Changes.stop(null);
                        try {
                            store.clear();
                            encryption.clear();
                        } catch (Exception unavailable) {
                            invoke.reject("Session unavailable", "STORAGE");
                            return;
                        }
                    }
                    invoke.reject("Request failed", failure.code);
                } catch (Exception unavailable) {
                    // Neither error bodies nor platform exceptions may cross IPC or reach logs.
                    invoke.reject("Request failed", "UNAVAILABLE");
                }
            });
            return true;
        } catch (RejectedExecutionException busy) {
            invoke.reject("Reader busy", "BUSY");
            return false;
        }
    }

    static String text(JSONObject args, String key, int limit) throws Exception {
        Object value = args.get(key);
        if (!(value instanceof String) || ((String) value).isEmpty()
                || ((String) value).length() > limit) throw new Server.Failure("INVALID");
        return (String) value;
    }

    @Command
    public void connect(Invoke invoke) {
        run(invoke, args -> {
            Changes.stop(null);
            pending = null;
            cancelOidc();
            typed = null;
            Server server = new Server(text(args, "origin", 512));
            LoginOptions options = loginOptions(server);
            encryption.clear();
            store.select(server);
            return options.guest(server, store);
        });
    }

    private static JSObject origin(Server server) {
        return new JSObject().put("origin", server.origin);
    }

    private static final class LoginOptions {
        final boolean password;
        final boolean passwordRecovery;
        final boolean administratorPasswordEnrollment;
        final boolean administratorMfaReset;
        final JSONObject oidc;
        final String provider;

        LoginOptions(JSONObject setup) throws Exception {
            if (setup.getBoolean("needsSetup")) throw new Server.Failure("SETUP");
            JSONArray methods = setup.getJSONArray("methods");
            boolean passwordEnabled = false;
            boolean oidcEnabled = false;
            for (int i = 0; i < methods.length(); i++) {
                if ("password".equals(methods.get(i))) passwordEnabled = true;
                if ("oidc".equals(methods.get(i))) oidcEnabled = true;
            }
            password = passwordEnabled;
            passwordRecovery = password && setup.optBoolean("passwordRecovery");
            administratorPasswordEnrollment = setup.optBoolean("administratorPasswordEnrollment");
            administratorMfaReset = setup.optBoolean("administratorMfaReset");
            oidc = oidcEnabled ? setup.getJSONObject("oidc") : null;
            provider = oidc == null ? null : text(oidc, "name", 256);
            if (!password && oidc == null) throw new Server.Failure("SIGN_IN_METHOD");
        }

        JSObject guest(Server server, SessionStore store) throws Exception {
            JSObject guest = origin(server).put("password", password)
                    .put("passwordRecovery", passwordRecovery)
                    .put("administratorPasswordEnrollment", administratorPasswordEnrollment)
                    .put("administratorMfaReset", administratorMfaReset);
            if (provider != null) {
                JSONArray accounts = new JSONArray();
                for (SessionStore.ProviderAccount account : store.providerAccounts(server)) {
                    accounts.put(new JSObject().put("id", account.id).put("name", account.name));
                }
                guest.put("oidc", provider).put("providerAccounts", accounts);
            }
            return guest;
        }
    }

    private static LoginOptions loginOptions(Server server) throws Exception {
        return new LoginOptions(new JSONObject(server.request(Server.Route.SETUP, null, null, null, 0))
                .getJSONObject("data"));
    }

    private JSObject guest(Server server) {
        try {
            return loginOptions(server).guest(server, store);
        } catch (Exception unavailable) {
            return origin(server).put("password", false).put("loginUnavailable", true);
        }
    }

    private Server selected(JSONObject args) throws Exception {
        Server server = store.server();
        if (server == null || !server.origin.equals(args.get("origin")))
            throw new Server.Failure("STALE");
        return server;
    }

    @Command
    public void start(Invoke invoke) {
        run(invoke, args -> {
            pending = null;
            cancelOidc();
            Server server = selected(args);
            // The password of the account can unlock it, and only a sign-in gives its key.
            Session current = store.read(server);
            if (current != null && !current.owner.equals(args.opt("owner"))) throw new Server.Failure("STALE");
            String username = text(args, "username", 256);
            typed = current == null ? username : current.login;
            JSONObject body = new JSONObject()
                    .put("username", username)
                    .put("credentialRequest", text(args, "credentialRequest", 4096));
            putDevice(body, args);
            JSONObject data = new JSONObject(server.request(Server.Route.START, null,
                    body.toString(), null, 0)).getJSONObject("data");
            pending = text(data, "login", 128);
            return new JSObject().put("login", pending)
                    .put("credentialResponse", text(data, "credentialResponse", 4096))
                    .put("expiresAt", text(data, "expiresAt", 64));
        });
    }

    @Command
    public void finish(Invoke invoke) {
        run(invoke, args -> {
            Changes.stop(null);
            String login = pending;
            pending = null;
            Server server = selected(args);
            if (login == null || !login.equals(args.get("login"))) throw new Server.Failure("STALE");
            JSONObject body = new JSONObject().put("login", login)
                    .put("credentialFinalization", text(args, "credentialFinalization", 4096))
                    .put("serverProof", text(args, "serverProof", 128));
            JSONObject data = new JSONObject(server.request(Server.Route.FINISH, null,
                    body.toString(), null, 0)).getJSONObject("data");
            Session previous = store.read(server);
            if (previous != null && !previous.owner.equals(data.getJSONObject("user").get("id"))) {
                revoke(server, newSession(server, data, typed));
                throw new Server.Failure("STALE");
            }
            try {
                JSObject answer = saveSession(server, data, null);
                putDevice(answer, data);
                return answer;
            } finally {
                if (previous != null) revoke(server, previous);
            }
        });
    }

    /** The token by which the server knows this phone. The page keeps it, also after signing out. */
    private static void putDevice(JSONObject to, JSONObject from) throws Exception {
        if (from.has("device")) to.put("device", text(from, "device", 128));
    }

    private static Session newSession(Server server, JSONObject data, String signInName) throws Exception {
        return new Session(server.origin, data.getJSONObject("user").getString("id"),
                Session.expiry(data.getString("expiresAt")), data.getString("token"), signInName);
    }

    private JSObject saveSession(Server server, JSONObject data, OidcLogin login) throws Exception {
        Session session = newSession(server, data, login == null ? typed : login.account.place());
        try {
            if (login != null) {
                if (Boolean.TRUE.equals(data.getJSONObject("user").opt("pending")))
                    throw new Server.Failure("APPROVAL");
                if (!activeOidc(login)) throw new Server.Failure("OIDC");
                store.checkProvider(server, login.account, session.owner);
            }
            JSObject answer = account(server, session);
            synchronized (this) {
                if (login != null) {
                    if (!activeOidc(login)) throw new Server.Failure("OIDC");
                    store.saveProvider(server, login.account, session.owner);
                }
                store.save(session);
            }
            return answer;
        } catch (Exception failed) {
            encryption.lock();
            try {
                store.clear();
            } finally {
                revoke(server, session);
            }
            throw failed;
        }
    }

    @Command
    public void password_recovery(Invoke invoke) {
        long started = lifecycle;
        run(invoke, args -> {
            Server server = selected(args);
            if (!loginOptions(server).passwordRecovery) throw new Server.Failure("SIGN_IN_METHOD");
            main.post(() -> {
                Activity activity = presentingActivity(invoke);
                if (paused || started != lifecycle || activity == null) {
                    invoke.reject("Recovery interrupted", "CANCELLED");
                    return;
                }
                try {
                    Uri landing = Uri.parse(server.origin + "/auth/recover");
                    activity.startActivity(new Intent(Intent.ACTION_VIEW, landing)
                            .addCategory(Intent.CATEGORY_BROWSABLE));
                    invoke.resolve(new JSObject());
                } catch (Exception unavailable) {
                    invoke.reject("Couldn’t open recovery", "RECOVERY");
                }
            });
            return null;
        });
    }

    @Command
    public void open_account_management(Invoke invoke) {
        long started = lifecycle;
        run(invoke, args -> {
            if (args.length() != 2) throw new Server.Failure("INVALID");
            Server server = selected(args);
            Session current = session(server, args);
            if (!administrator(user(server, current))) throw new Server.Failure("FORBIDDEN");
            synchronized (this) {
                long revision = signInRevision;
                main.post(() -> openAccountManagement(invoke, current, started, revision));
            }
            return null;
        });
    }

    private synchronized void openAccountManagement(Invoke invoke, Session current, long started, long revision) {
        Activity activity = presentingActivity(invoke);
        if (paused || started != lifecycle || signInRevision != revision || activity == null
                || current.expires <= System.currentTimeMillis()) {
            invoke.reject("Browser launch interrupted", "CANCELLED");
            return;
        }
        try {
            activity.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(current.origin + "/"))
                    .addCategory(Intent.CATEGORY_BROWSABLE));
            invoke.resolve(new JSObject());
        } catch (Exception unavailable) {
            invoke.reject("Couldn’t open the browser", "UNAVAILABLE");
        }
    }

    @Command
    public void oidc_sign_in(Invoke invoke) {
        long started = lifecycle;
        run(invoke, args -> {
            Server server = selected(args);
            if (store.read(server) != null) throw new Server.Failure("STALE");
            JSONObject options = loginOptions(server).oidc;
            if (options == null) throw new Server.Failure("SIGN_IN_METHOD");
            SessionStore.ProviderAccount account = store.selectProvider(server, args);
            pending = null;
            typed = null;
            synchronized (this) {
                long revision = signInRevision;
                main.post(() -> launchOidc(invoke, server, options, account, started, revision));
            }
            return null;
        });
    }

    private synchronized boolean activeOidc(OidcLogin login) {
        return oidcLogin == login && !login.expired();
    }

    private synchronized void cancelOidc() {
        signInRevision++;
        endOidc(null, "CANCELLED");
    }

    private synchronized void endOidc(OidcLogin expected, String error) {
        OidcLogin login = oidcLogin;
        if (login == null || (expected != null && login != expected)) return;
        oidcLogin = null;
        main.removeCallbacksAndMessages(login);
        main.post(login::close);
        if (error != null) login.invoke.reject("Single sign-on interrupted", error);
    }

    private synchronized void launchOidc(
            Invoke invoke, Server server, JSONObject options, SessionStore.ProviderAccount account,
            long started, long revision) {
        Activity activity = presentingActivity(invoke);
        if (oidcLogin != null || picker != null || paused || started != lifecycle
                || signInRevision != revision || activity == null) {
            invoke.reject("Reader busy", "BUSY");
            return;
        }
        try {
            OidcLogin login = new OidcLogin(invoke, server, activity, options, account);
            oidcLogin = login;
            main.postAtTime(() -> endOidc(login, "OIDC"), login, SystemClock.uptimeMillis() + OidcLogin.LIFETIME);
            login.discover((configuration, failure) -> {
                if (!activeOidc(login)) return;
                if (paused || started != lifecycle || presentingActivity(invoke) == null) {
                    endOidc(login, "CANCELLED");
                    return;
                }
                try {
                    startActivityForResult(invoke, login.browser(configuration), "oidcResult");
                } catch (Exception unavailable) {
                    endOidc(login, "OIDC");
                }
            });
        } catch (Exception unavailable) {
            if (oidcLogin != null) endOidc(oidcLogin, "OIDC");
            else invoke.reject("Single sign-on unavailable", "OIDC");
        }
    }

    @ActivityCallback
    private void oidcResult(Invoke invoke, ActivityResult result) {
        OidcLogin login;
        synchronized (this) {
            login = oidcLogin;
            if (login == null || login.invoke.getId() != invoke.getId()) return;
        }
        if (result.getResultCode() != Activity.RESULT_OK) {
            endOidc(login, "CANCELLED");
            return;
        }
        try {
            login.exchange(result.getData(), (token, failure) -> {
                if (!activeOidc(login)) return;
                if (token == null) {
                    endOidc(login, "OIDC");
                    return;
                }
                boolean queued = run(invoke, args -> {
                    if (!activeOidc(login)) return null;
                    try {
                        Server server = selected(args);
                        if (!login.server.origin.equals(server.origin) || store.read(server) != null)
                            throw new Server.Failure("STALE");
                        String body = login.sessionBody(token.idToken);
                        JSONObject data = new JSONObject(server.request(Server.Route.OIDC_SESSION, null,
                                body, null, 0)).getJSONObject("data");
                        return saveSession(server, data, login);
                    } finally {
                        endOidc(login, null);
                    }
                });
                if (!queued) endOidc(login, null);
            });
        } catch (Exception unavailable) {
            endOidc(login, "OIDC");
        }
    }

    private static JSONObject user(Server server, Session session) throws Exception {
        JSONObject user = new JSONObject(server.request(Server.Route.ME, session, null, null, 0))
                .getJSONObject("data");
        session.check(server.origin, user.getString("id"));
        if (!Boolean.FALSE.equals(user.opt("pending")) || !Boolean.FALSE.equals(user.opt("disabled")))
            throw new Server.Failure("DENIED");
        return user;
    }

    private static boolean administrator(JSONObject user) {
        return "administrator".equals(user.opt("role"));
    }

    private JSObject account(Server server, Session session) throws Exception {
        JSONObject user = user(server, session);
        return origin(server).put("owner", session.owner).put("expires", session.expires)
                .put("displayName", session.display(text(user, "displayName", 512)))
                .put("username", session.display(text(user, "username", 256)))
                .put("administrator", administrator(user))
                .put("encryption", encryption.state(server, session, user));
    }

    private static final class ActiveSessions {
        final JSONArray items = new JSONArray();
        final String current;
        final long expires;

        ActiveSessions(Server server, Session session) throws Exception {
            this(server.request(Server.Route.SESSIONS, session, null, null, 0), session);
        }

        ActiveSessions(String payload, Session session) throws Exception {
            JSONObject response = new JSONObject(payload);
            JSONArray rows = response.getJSONArray("items");
            if (rows.length() != response.getInt("total")) throw new Server.Failure("RESPONSE");
            HashSet<String> seen = new HashSet<>();
            String currentId = null;
            long currentExpiry = 0;
            for (int i = 0; i < rows.length(); ++i) {
                JSONObject item = rows.getJSONObject(i);
                String id = Server.id(session.display(text(item, "id", 36)));
                Object isCurrent = item.get("current");
                Object agent = item.get("userAgent");
                if (!seen.add(id) || !(isCurrent instanceof Boolean)
                        || !(agent instanceof String) || ((String) agent).length() > 512)
                    throw new Server.Failure("RESPONSE");
                if (Boolean.TRUE.equals(isCurrent)) {
                    if (currentId != null) throw new Server.Failure("RESPONSE");
                    currentId = id;
                    currentExpiry = Session.expiry(text(item, "expiresAt", 40));
                }
                JSObject row = new JSObject().put("id", id).put("current", isCurrent)
                        .put("createdAt", session.display(text(item, "createdAt", 40)))
                        .put("lastUsedAt", session.display(text(item, "lastUsedAt", 40)))
                        .put("userAgent", session.display((String) agent));
                if (item.has("ip")) row.put("ip", session.display(text(item, "ip", 64)));
                items.put(row);
            }
            if (currentId == null) throw new Server.Failure("RESPONSE");
            current = currentId;
            expires = currentExpiry;
        }
    }

    @Command
    public void sessions(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            ActiveSessions active = new ActiveSessions(server, session(server, args));
            return new JSObject().put("items", active.items).put("total", active.items.length());
        });
    }

    @Command
    public void end_sessions(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            if (args.has("id")) {
                String target = Server.id(text(args, "id", 36));
                ActiveSessions active = new ActiveSessions(server, session);
                server.endSession(session, active.current, target);
            } else {
                server.request(Server.Route.END_OTHER_SESSIONS, session, "{}", null, 0);
            }
            return new JSObject();
        });
    }

    @Command
    public void password_policy(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            session(server, args);
            JSONObject setup = new JSONObject(server.request(Server.Route.SETUP, null, null, null, 0))
                    .getJSONObject("data");
            return new JSObject().put("passwordMinLength", setup.getInt("passwordMinLength"));
        });
    }

    @Command
    public void password_start(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            JSONObject body = new JSONObject()
                    .put("credentialRequest", text(args, "credentialRequest", 4096))
                    .put("registrationRequest", text(args, "registrationRequest", 4096));
            putDevice(body, args);
            JSONObject data = new JSONObject(server.request(Server.Route.PASSWORD_START,
                    session, body.toString(), null, 0)).getJSONObject("data");
            return new JSObject().put("change", session.display(text(data, "change", 128)))
                    .put("credentialResponse", session.display(text(data, "credentialResponse", 4096)))
                    .put("registrationResponse", session.display(text(data, "registrationResponse", 4096)))
                    .put("expiresAt", session.display(text(data, "expiresAt", 64)));
        });
    }

    @Command
    public void password_finish(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            JSONObject body = new JSONObject().put("change", text(args, "change", 128))
                    .put("credentialFinalization", text(args, "credentialFinalization", 4096))
                    .put("serverProof", text(args, "serverProof", 128))
                    .put("registrationRecord", text(args, "registrationRecord", 4096));
            server.request(Server.Route.PASSWORD_FINISH, session, body.toString(), null, 0);
            return new JSObject();
        });
    }

    @Command
    public void unlock(Invoke invoke) {
        run(invoke, args -> {
            Changes.stop(null);
            Server server = selected(args);
            Session session = session(server, args);
            JSONObject secret = args.getJSONObject("secret");
            String kind = text(secret, "kind", 16);
            if (!kind.matches("password|passphrase|recovery_key")) throw new Server.Failure("INVALID");
            String field = kind.equals("password") ? "exportKey" : kind.equals("passphrase") ? kind : "key";
            encryption.unlock(server, session, user(server, session),
                    new JSONObject().put("kind", kind).put(field, text(secret, field, 1024)),
                    args.getBoolean("stay"),
                    args.has("reviewedKey") ? text(args, "reviewedKey", 22) : null,
                    args.optLong("reviewedEpoch", 0));
            return account(server, session);
        });
    }

    @Command
    public void acknowledgeStartOver(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            encryption.acknowledgeStartOver(session);
            return account(server, session);
        });
    }

    @Command
    public void startOver(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            encryption.startOver(server, session, text(args, "kid", 22));
            return account(server, session);
        });
    }

    @Command
    public void recoveryKey(Invoke invoke) {
        run(invoke, args -> new JSObject().put("key",
                encryption.newRecoveryKey(session(selected(args), args))));
    }

    @Command
    public void vaultAccess(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            String access = text(args, "access", 20);
            if ("server".equals(access)) encryption.openToServer(session);
            else if ("end_to_end".equals(access)) encryption.onlyMyDevices(session,
                    text(args, "key", 1024), text(args, "passphrase", 1024));
            else throw new Server.Failure("INVALID");
            return account(server, session);
        });
    }

    @Command
    public void repairServerKey(Invoke invoke) {
        run(invoke, args -> {
            encryption.restoreServerKey(session(selected(args), args));
            return new JSObject();
        });
    }

    @Command
    public void passwordSlot(Invoke invoke) {
        run(invoke, args -> {
            encryption.updatePasswordSlot(session(selected(args), args), text(args, "exportKey", 1024));
            return new JSObject();
        });
    }

    @Command
    public void stay(Invoke invoke) {
        run(invoke, args -> {
            encryption.stay(session(selected(args), args), args.getBoolean("stay"));
            return new JSObject();
        });
    }

    @Command
    public void sync(Invoke invoke) {
        run(invoke, args -> {
            encryption.sync(session(selected(args), args));
            return new JSObject();
        });
    }

    @Command
    public void problems(Invoke invoke) {
        run(invoke, args -> {
            Session session = session(selected(args), args);
            JSONArray problems = encryption.problems(session);
            session.display(problems.toString());
            return new JSObject().put("items", problems);
        });
    }

    @Command
    public void keyOf(Invoke invoke) {
        run(invoke, args -> {
            Session session = session(selected(args), args);
            Object key = encryption.keyOf(session, text(args, "account", 36));
            session.display(key.toString());
            return new JSObject().put("key", key);
        });
    }

    @Command
    public void acceptKey(Invoke invoke) {
        run(invoke, args -> {
            JSONObject accepted = new JSONObject().put("account", text(args, "account", 36))
                    .put("code", text(args, "code", 256)).put("verified", args.getBoolean("verified"));
            if (args.has("target")) accepted.put("target", text(args, "target", 36));
            encryption.acceptKey(session(selected(args), args), accepted);
            return new JSObject();
        });
    }

    @Command
    public void restore(Invoke invoke) {
        run(invoke, args -> {
            Changes.stop(null);
            pending = null;
            Server server = store.server();
            if (server == null) return new JSObject();
            Session session = store.readStored(server);
            if (session != null && session.expired()) {
                try {
                    session = revalidate(server, session);
                    store.saveExpiry(session);
                } catch (Server.Failure failed) {
                    if (!"DENIED".equals(failed.code) && !"SESSIONS_UNAVAILABLE".equals(failed.code))
                        throw failed;
                    store.clear();
                    session = null;
                }
            }
            if (session != null) return account(server, session);
            encryption.clear();
            return guest(server);
        });
    }

    @Command
    public void goals(Invoke invoke) {
        run(invoke, args -> page(args, Server.Route.GOALS));
    }

    @Command
    public void projects(Invoke invoke) {
        run(invoke, args -> page(args, Server.Route.PROJECTS));
    }

    @Command
    public void tasks(Invoke invoke) {
        run(invoke, args -> page(args, Server.Route.TASKS));
    }

    @Command
    public void planning_progress(Invoke invoke) {
        run(invoke, args -> page(args, Server.Route.PROGRESS));
    }

    @Command
    public void open_tasks(Invoke invoke) {
        run(invoke, args -> page(args, Server.Route.OPEN_TASKS));
    }

    @Command
    public void selected_tasks(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            JSONArray ids = args.getJSONArray("projects");
            ArrayList<String> projects = new ArrayList<>();
            for (int i = 0; i < ids.length(); i++) projects.add(ids.getString(i));
            JSONObject page = new JSONObject(server.selectedTasks(session, projects, args.getInt("offset")));
            return rows(page, Server.Route.SELECTED_TASKS, item -> {
                if (!projects.contains(item.getString("projectId"))) throw new Server.Failure("RESPONSE");
                return selectedTask(session, item);
            });
        });
    }

    @Command
    public void search(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            JSONObject page = new JSONObject(server.search(session, text(args, "term", 256), args.getInt("offset")));
            return rows(page, Server.Route.SEARCH, item -> hit(session, item));
        });
    }

    private Session session(Server server, JSONObject args) throws Exception {
        Session session = store.read(server);
        if (session == null) throw new Server.Failure("DENIED");
        if (!session.owner.equals(args.get("owner"))) throw new Server.Failure("STALE");
        return session.with(encryption.device(session));
    }

    static JSObject row(Session session, JSONObject item, String project) throws Exception {
        if (!project.equals(item.get("projectId")) || !JSONObject.NULL.equals(item.get("parentTaskId")))
            throw new Server.Failure("RESPONSE");
        return taskRow(session, item);
    }

    private static JSObject taskRow(Session session, JSONObject item) throws Exception {
        return summary(session, item).put("revision", text(item, "revision", 19));
    }

    private static JSObject selectedTask(Session session, JSONObject item) throws Exception {
        return taskRow(session, item)
                .put("projectId", Server.record(text(item, "projectId", 36)))
                .put("parentTaskId", nullable(session, item, "parentTaskId"));
    }

    private static JSObject summary(Session session, JSONObject item) throws Exception {
        JSObject row = new JSObject();
        for (String key : new String[]{"id", "title", "status", "end"}) row.put(key, nullable(session, item, key));
        return row;
    }

    private static Object nullable(Session session, JSONObject item, String key) throws Exception {
        return item.get(key) == JSONObject.NULL ? JSONObject.NULL : session.display(text(item, key, 1024));
    }

    private static JSObject project(Session session, JSONObject item, boolean archived) throws Exception {
        if (!Boolean.valueOf(archived).equals(item.get("archived"))) throw new Server.Failure("RESPONSE");
        return summary(session, item).put("archived", archived)
                .put("start", nullable(session, item, "start"))
                .put("goalId", nullable(session, item, "goalId"));
    }

    private static JSObject goal(Session session, JSONObject item) throws Exception {
        return new JSObject().put("id", session.display(text(item, "id", 36)))
                .put("title", session.display(text(item, "title", 1024)));
    }

    private static Object color(JSONObject item) throws Exception {
        if (item.get("color") == JSONObject.NULL) return JSONObject.NULL;
        JSONArray source = item.getJSONArray("color");
        if (source.length() != 3) throw new Server.Failure("RESPONSE");
        JSONArray color = new JSONArray();
        for (int i = 0; i < 3; i++) color.put(count(source.get(i)));
        return color;
    }

    private static Object count(Object value) throws Exception {
        if (!(value instanceof Integer) || (int) value < 0) throw new Server.Failure("RESPONSE");
        return value;
    }

    private static JSObject progress(Session session, JSONObject item) throws Exception {
        JSONObject progress = item.getJSONObject("progress");
        return new JSObject().put("id", session.display(text(item, "id", 36)))
                .put("progress", new JSONObject().put("done", count(progress.get("done")))
                        .put("total", count(progress.get("total"))))
                .put("overdue", count(item.get("overdue")));
    }

    private static JSObject hit(Session session, JSONObject item) throws Exception {
        String kind = text(item, "kind", 7);
        if (!kind.matches("goal|project|task")) throw new Server.Failure("RESPONSE");
        JSObject hit = goal(session, item).put("kind", kind).put("revision", text(item, "revision", 19));
        return kind.equals("task") ? hit.put("projectId", Server.record(text(item, "projectId", 36))) : hit;
    }

    private interface Row {
        JSObject read(JSONObject item) throws Exception;
    }

    private static JSObject rows(JSONObject page, Server.Route route, Row row) throws Exception {
        JSONArray items = page.getJSONArray("items");
        if (items.length() > Server.pageSize(route)) throw new Server.Failure("RESPONSE");
        JSONArray rows = new JSONArray();
        for (int i = 0; i < items.length(); i++) rows.put(row.read(items.getJSONObject(i)));
        return new JSObject().put("items", rows).put("total", page.getInt("total"));
    }

    private JSObject page(JSONObject args, Server.Route route) throws Exception {
        Server server = selected(args);
        Session session = session(server, args);
        String project = route == Server.Route.TASKS ? text(args, "project", 36) : null;
        boolean archived = args.has("archived");
        if (archived && !Boolean.TRUE.equals(args.get("archived"))) throw new Server.Failure("INVALID");
        JSONObject page = new JSONObject(server.page(route, session, project, args.getInt("offset"), archived));
        session.check(server.origin, session.owner);
        return rows(page, route, item -> {
            switch (route) {
                case GOALS:
                    return goal(session, item).put("color", color(item));
                case PROJECTS:
                    return project(session, item, archived);
                case PROGRESS:
                    return progress(session, item);
                case OPEN_TASKS:
                    return selectedTask(session, item);
                default:
                    return row(session, item, project);
            }
        });
    }

    @Command
    public void create(Invoke invoke) {
        long started = lifecycle;
        run(invoke, args -> {
            if (paused || started != lifecycle) throw new Server.Failure("BUSY");
            Server server = selected(args);
            Session session = session(server, args);
            String project = text(args, "project", 36);
            String title = title(args);
            Server.Reply current = server.project(session, project);
            JSONObject parent = new JSONObject(current.body).getJSONObject("data");
            if (!project.equals(parent.get("id"))) throw new Server.Failure("RESPONSE");
            if (!Boolean.FALSE.equals(parent.get("archived"))) throw new Server.Failure("CONFLICT");
            String revision = text(parent, "revision", 19);
            current.check(revision);
            String body = new JSONObject().put("title", title).toString();
            if (paused || started != lifecycle) throw new Server.Failure("BUSY");
            Server.Reply created = server.create(session, project, body, revision);
            session.check(server.origin, session.owner);
            JSONObject data = new JSONObject(created.body).getJSONObject("data");
            created.checkCreated(project, text(data, "id", 36), text(data, "revision", 19));
            if (!title.equals(data.get("title")) || !"todo".equals(data.get("status")))
                throw new Server.Failure("RESPONSE");
            return row(session, data, project);
        });
    }

    private static String title(JSONObject args) throws Exception {
        String title = text(args, "title", 320);
        if (title.codePointCount(0, title.length()) > 160 || title.trim().isEmpty()
                || title.codePoints().anyMatch(Character::isISOControl))
            throw new Server.Failure("TITLE");
        return title;
    }

    @Command
    public void createGoal(Invoke invoke) {
        createEntry(invoke, Server.Route.CREATE_GOAL);
    }

    @Command
    public void createProject(Invoke invoke) {
        createEntry(invoke, Server.Route.CREATE_PROJECT);
    }

    private void createEntry(Invoke invoke, Server.Route route) {
        long started = lifecycle;
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            String title = title(args);
            JSONObject body = new JSONObject().put("title", title);
            boolean project = route == Server.Route.CREATE_PROJECT;
            Object goalId = JSONObject.NULL;
            if (project && args.has("goalId")) {
                goalId = Server.record(text(args, "goalId", 36));
                body.put("goalId", goalId);
            }
            if (paused || started != lifecycle) throw new Server.Failure("BUSY");
            Server.Reply created = server.createEntry(route, session, body.toString());
            session.check(server.origin, session.owner);
            JSONObject data = new JSONObject(created.body).getJSONObject("data");
            String revision = text(data, "revision", 19);
            created.checkEntry(route, text(data, "id", 36), revision);
            if (!title.equals(data.get("title"))) throw new Server.Failure("RESPONSE");
            if (!project) return goal(session, data).put("revision", revision);
            Object associated = data.get("goalId");
            if (!goalId.equals(associated) || !"open".equals(data.get("status"))
                    || !JSONObject.NULL.equals(data.get("end"))) throw new Server.Failure("RESPONSE");
            return summary(session, data).put("revision", revision).put("goalId", associated);
        });
    }

    @Command
    public void views(Invoke invoke) {
        run(invoke, args -> Views.list(tables(args), boards(args), roadmaps(args)));
    }

    @Command
    public void table(Invoke invoke) {
        run(invoke, args -> {
            Object offset = args.get("offset");
            if (!(offset instanceof Integer)) throw new Server.Failure("PAGE");
            Server.checkTableOffset((int) offset);
            return tables(args).read(text(args, "view", 36), (int) offset);
        });
    }

    @Command
    public void table_aggregates(Invoke invoke) {
        run(invoke, args -> tables(args).aggregates(
                text(args, "view", 36), text(args, "revision", 19), text(args, "groupBy", 8)));
    }

    @Command
    public void table_iteration_progress(Invoke invoke) {
        run(invoke, args -> {
            Object offset = args.get("offset");
            if (!(offset instanceof Integer)) throw new Server.Failure("PAGE");
            return tables(args).iterationProgress(
                    text(args, "view", 36), text(args, "revision", 19), (int) offset);
        });
    }

    @Command
    public void project_progress(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            String project = Server.record(text(args, "project", 36));
            String body = server.request(Server.Route.PROJECT_PROGRESS, session, null, project, 0);
            session.check(server.origin, session.owner);
            JSONArray samples = new JSONObject(body).getJSONArray("data");
            if (samples.length() > 366) throw new Server.Failure("RESPONSE");
            return new JSObject().put("data", samples);
        });
    }

    private Tables tables(JSONObject args) throws Exception {
        Server server = selected(args);
        return new Tables(server, session(server, args), text(args, "project", 36));
    }

    @Command
    public void board(Invoke invoke) {
        run(invoke, args -> boards(args).read(text(args, "view", 36)));
    }

    @Command
    public void roadmap(Invoke invoke) {
        run(invoke, args -> roadmaps(args).read(text(args, "view", 36)));
    }

    @Command
    public void dates(Invoke invoke) {
        long started = lifecycle;
        run(invoke, args -> {
            if (paused || started != lifecycle) throw new Server.Failure("BUSY");
            return roadmaps(args).dates(args, () -> !paused && started == lifecycle);
        });
    }

    private Roadmaps roadmaps(JSONObject args) throws Exception {
        Server server = selected(args);
        return new Roadmaps(server, session(server, args), text(args, "project", 36));
    }

    private Boards boards(JSONObject args) throws Exception {
        Server server = selected(args);
        return new Boards(server, session(server, args), text(args, "project", 36));
    }

    @Command
    public void move(Invoke invoke) {
        long started = lifecycle;
        run(invoke, args -> {
            if (paused || started != lifecycle) throw new Server.Failure("BUSY");
            return boards(args).move(args, () -> !paused && started == lifecycle);
        });
    }

    private static final String[] entryFields = {"title", "description"};
    private static final String[] detailFields = {"title", "description", "priority", "status"};

    private static String detail(JSONObject values, String field, boolean writing) throws Exception {
        Object raw = values.opt(field);
        if (!(raw instanceof String)) throw new Server.Failure("INVALID");
        String value = (String) raw;
        if (value.indexOf('\0') >= 0) throw new Server.Failure("INVALID");
        boolean valid;
        switch (field) {
            case "title":
                valid = !value.isEmpty() && value.length() <= 320
                        && value.codePointCount(0, value.length()) <= 160
                        && !whiteSpace(value.codePointAt(0))
                        && !whiteSpace(value.codePointBefore(value.length()));
                break;
            case "description":
                valid = value.length() <= Server.MAX_PLANNING_TEXT_BYTES
                        && (!writing || value.getBytes(StandardCharsets.UTF_8).length <= Server.MAX_PLANNING_TEXT_BYTES);
                break;
            case "priority":
                valid = value.matches("low|medium|high|urgent");
                break;
            case "status":
                valid = value.matches("todo|inProgress|done");
                break;
            default:
                valid = false;
        }
        if (!valid) throw new Server.Failure("INVALID");
        return value;
    }

    // Rust trims Unicode White_Space before storing task titles.
    private static boolean whiteSpace(int codePoint) {
        return Character.isSpaceChar(codePoint) || (codePoint >= 9 && codePoint <= 13)
                || codePoint == 0x85;
    }

    @Command
    public void task(Invoke invoke) {
        long started = lifecycle;
        run(invoke, args -> details(args, null, null, started));
    }

    @Command
    public void taskies_time_links(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            Server.Reply reply = server.taskTime(session, text(args, "project", 36), text(args, "task", 36), null);
            JSONArray imported = new JSONObject(reply.body).optJSONArray("taskiesTime");
            JSONArray links = new JSONArray();
            if (imported != null) {
                if (imported.length() > 32) throw new Server.Failure("RESPONSE");
                for (int i = 0; i < imported.length(); i++) {
                    JSONObject link = imported.getJSONObject(i);
                    Object count = link.get("entryCount");
                    if (!(count instanceof Integer) || (int) count < 0 || (int) count > 250)
                        throw new Server.Failure("RESPONSE");
                    links.put(new JSONObject()
                            .put("server", session.display(text(link, "server", 2048)))
                            .put("id", session.display(text(link, "id", 400)))
                            .put("entryCount", count));
                }
            }
            return new JSObject().put("links", links);
        });
    }

    @Command
    public void taskies_time_entries(Invoke invoke) {
        run(invoke, args -> {
            Server server = selected(args);
            Session session = session(server, args);
            JSONObject filter = new JSONObject()
                    .put("server", text(args, "server", 2048))
                    .put("id", text(args, "id", 400));
            Server.Reply reply = server.taskTime(session, text(args, "project", 36), text(args, "task", 36), filter.toString());
            JSONArray source = new JSONObject(reply.body).getJSONArray("entries");
            if (source.length() > 250) throw new Server.Failure("RESPONSE");
            JSONArray entries = new JSONArray();
            for (int i = 0; i < source.length(); i++) {
                JSONObject raw = source.getJSONObject(i);
                Object note = raw.get("note");
                if (!(note instanceof String) || ((String) note).length() > 2000)
                    throw new Server.Failure("RESPONSE");
                JSONObject clean = new JSONObject()
                        .put("id", session.display(text(raw, "id", 400)))
                        .put("note", session.display((String) note));
                for (String key : new String[]{"startedAt", "endedAt", "pausedAt", "pausedMs", "createdAt", "updatedAt", "elapsedMs"}) {
                    Object value = raw.get(key);
                    if (value != JSONObject.NULL && !(value instanceof Integer) && !(value instanceof Long))
                        throw new Server.Failure("RESPONSE");
                    clean.put(key, value);
                }
                entries.put(clean);
            }
            return new JSObject().put("entries", entries);
        });
    }

    @Command
    public void patch(Invoke invoke) {
        long started = lifecycle;
        run(invoke, args -> {
            if (paused || started != lifecycle) throw new Server.Failure("BUSY");
            return details(args, text(args, "revision", 19), patch(args, detailFields), started);
        });
    }

    private static JSONObject patch(JSONObject args, String[] fields) throws Exception {
        JSONObject input = args.optJSONObject("patch");
        if (input == null || input.length() == 0) throw new Server.Failure("INVALID");
        JSONObject patch = new JSONObject();
        for (String field : fields) {
            if (input.has(field)) patch.put(field, detail(input, field, true));
        }
        if (input.length() != patch.length()) throw new Server.Failure("INVALID");
        return patch;
    }

    @Command
    public void goalDetails(Invoke invoke) {
        long started = lifecycle;
        run(invoke, args -> entryDetails(args, Server.Route.GOAL, started));
    }

    @Command
    public void projectDetails(Invoke invoke) {
        long started = lifecycle;
        run(invoke, args -> entryDetails(args, Server.Route.PROJECT, started));
    }

    private JSObject entryDetails(JSONObject args, Server.Route route, long started) throws Exception {
        Server server = selected(args);
        Session session = session(server, args);
        String entry = text(args, "entry", 36);
        String revision = args.has("revision") ? text(args, "revision", 19) : null;
        JSONObject patch = args.has("patch") ? patch(args, entryFields) : null;
        if (paused || started != lifecycle) throw new Server.Failure("BUSY");
        Server.Reply reply = server.entry(route, session, entry, revision, patch == null ? null : patch.toString());
        session.check(server.origin, session.owner);
        JSONObject data = new JSONObject(reply.body).getJSONObject("data");
        if (!entry.equals(data.get("id"))) throw new Server.Failure("RESPONSE");
        if (route == Server.Route.PROJECT && !Boolean.FALSE.equals(data.get("archived")))
            throw new Server.Failure(revision == null ? "MISSING" : "RESPONSE");
        return detailResult(session, reply, data, entry, revision, patch, entryFields);
    }

    private JSObject details(JSONObject args, String revision, JSONObject patch, long started) throws Exception {
        Server server = selected(args);
        Session session = session(server, args);
        String project = text(args, "project", 36);
        String task = text(args, "task", 36);
        if (paused || started != lifecycle) throw new Server.Failure("BUSY");
        Server.Reply reply = server.task(session, project, task, revision, patch == null ? null : patch.toString());
        session.check(server.origin, session.owner);
        JSONObject data = new JSONObject(reply.body).getJSONObject("data");
        if (!task.equals(data.get("id")) || !project.equals(data.get("projectId"))
                || !JSONObject.NULL.equals(data.get("parentTaskId")))
            throw new Server.Failure("RESPONSE");
        return detailResult(session, reply, data, task, revision, patch, detailFields);
    }

    private static JSObject detailResult(Session session, Server.Reply reply, JSONObject data,
            String id, String revision, JSONObject patch, String[] fields) throws Exception {
        String latest = text(data, "revision", 19);
        reply.check(latest);
        if (revision != null && Long.parseLong(latest) <= Long.parseLong(revision))
            throw new Server.Failure("RESPONSE");
        JSObject result = new JSObject().put("id", id).put("revision", latest);
        for (String field : fields) {
            String value = detail(data, field, false);
            if (patch != null && patch.has(field) && !value.equals(patch.get(field)))
                throw new Server.Failure("RESPONSE");
            result.put(field, session.display(value));
        }
        return result;
    }

    private Backup backup(JSONObject args) throws Exception {
        Server server = selected(args);
        return new Backup(server, session(server, args), BackupDocument::scratch);
    }

    @Command
    public void backupSave(Invoke invoke) {
        pick(invoke, true);
    }

    @Command
    public void backupPreview(Invoke invoke) {
        pick(invoke, false);
    }

    private void pick(Invoke invoke, boolean save) {
        long started = lifecycle;
        run(invoke, args -> {
            Backup backup = backup(args);
            boolean encrypted = BackupRequest.password(args) != null;
            Intent intent = new Intent(save ? Intent.ACTION_CREATE_DOCUMENT : Intent.ACTION_OPEN_DOCUMENT)
                    .addCategory(Intent.CATEGORY_OPENABLE);
            if (save) {
                BackupRequest.selection(args);
                intent.setType(encrypted ? "application/octet-stream" : "application/zip");
                intent.putExtra(Intent.EXTRA_TITLE, "milestones-backup.zip" + (encrypted ? ".age" : ""));
            } else {
                intent.setType("*/*");
            }
            new Handler(Looper.getMainLooper()).post(() -> {
                if (picker != null || paused || started != lifecycle || presentingActivity(invoke) == null) {
                    invoke.reject("Reader busy", "BUSY");
                    return;
                }
                try {
                    backup.check();
                    picker = backup;
                    request = invoke.getId();
                    startActivityForResult(invoke, intent, save ? "saveDocument" : "openDocument");
                } catch (Exception unavailable) {
                    picker = null;
                    invoke.reject("Picker unavailable", "UNAVAILABLE");
                }
            });
            return null;
        });
    }

    @ActivityCallback
    private void saveDocument(Invoke invoke, ActivityResult result) {
        document(invoke, result, true);
    }

    @ActivityCallback
    private void openDocument(Invoke invoke, ActivityResult result) {
        document(invoke, result, false);
    }

    private void document(Invoke invoke, ActivityResult result, boolean save) {
        Backup backup = picker;
        if (backup == null || request != invoke.getId()) return;
        picker = null;
        if (result.getResultCode() != Activity.RESULT_OK) {
            invoke.reject("Picker cancelled", "CANCELLED");
            return;
        }
        Activity activity = presentingActivity(invoke);
        Intent data = result.getData();
        Uri uri = data == null ? null : data.getData();
        if (activity == null || uri == null || !"content".equals(uri.getScheme())) {
            invoke.reject("Document unavailable", "INVALID");
            return;
        }
        BackupDocument document = new BackupDocument(activity.getContentResolver(), uri);
        transfer(invoke, backup, document, () -> {
            if (!DocumentsContract.isDocumentUri(activity, uri)) throw new Server.Failure("INVALID");
            JSONObject args = invoke.getArgs();
            String password = BackupRequest.password(args);
            if (save) {
                String saved = backup.save(activity.getCacheDir(), BackupRequest.selection(args).toString(),
                        password, document::write);
                return BackupRequest.saved(new JSONObject(saved));
            }
            try (InputStream input = document.read()) {
                return backup.preview(activity.getCacheDir(), input, password, (handle, body) ->
                        new JSObject().put("handle", handle).put("preview", BackupRequest.summary(new JSONObject(body))));
            }
        });
    }

    private void transfer(Invoke invoke, Backup backup, BackupDocument document, Backup.Action<JSObject> action) {
        try {
            files.execute(() -> {
                try {
                    JSObject result = backup.transfer(action, () -> {
                        invoke.reject("Transfer interrupted", "UNAVAILABLE");
                        if (document != null) document.cancel();
                    });
                    if (!backup.cancelled()) invoke.resolve(result);
                } catch (Server.Failure failure) {
                    if (backup.cancelled()) return;
                    if ("DENIED".equals(failure.code)) {
                        // Serialize revocation with sign-in. Never clear a replacement session.
                        run(invoke, args -> {
                            backup.check();
                            throw failure;
                        });
                    } else {
                        invoke.reject("Transfer failed", failure.code);
                    }
                } catch (Exception unavailable) {
                    if (!backup.cancelled()) invoke.reject("Transfer failed", "UNAVAILABLE");
                }
            });
        } catch (RejectedExecutionException busy) {
            invoke.reject("Reader busy", "BUSY");
        }
    }

    @Command
    public void backupMerge(Invoke invoke) {
        restoreBackup(invoke, false);
    }

    @Command
    public void backupReplace(Invoke invoke) {
        restoreBackup(invoke, true);
    }

    private void restoreBackup(Invoke invoke, boolean replace) {
        long started = lifecycle;
        run(invoke, args -> {
            Backup backup = backup(args);
            String handle = text(args, "handle", 36);
            String replacement = replace ? BackupRequest.token(args, "replacementToken") : null;
            String transferToken = !replace && args.has("transferToken")
                    ? BackupRequest.token(args, "transferToken") : null;
            String password = BackupRequest.password(args);
            transfer(invoke, backup, null, () -> {
                if (paused || started != lifecycle) throw new Server.Failure("BUSY");
                return BackupRequest.summary(new JSONObject(backup.restore(handle, password, replacement, transferToken)));
            });
            return null;
        });
    }

    @Command
    public void backupDiscard(Invoke invoke) {
        run(invoke, args -> {
            backup(args).discard(text(args, "handle", 36));
            return new JSObject();
        });
    }

    @Command
    public void logout(Invoke invoke) {
        run(invoke, args -> {
            finishAssistant(null);
            Changes.stop(null);
            pending = null;
            cancelOidc();
            Server server = store.server();
            Session session = server == null ? null : store.readStored(server);
            typed = null;
            store.clear();
            encryption.clear();
            if (server == null) return new JSObject();
            boolean localOnly = session != null && !revoke(server, session);
            return guest(server).put("localOnly", localOnly);
        });
    }

    private static Session revalidate(Server server, Session session) throws Exception {
        ActiveSessions active = new ActiveSessions(server.sessionStatus(session), session);
        return session.renewed(active.expires);
    }

    private static boolean revoke(Server server, Session session) {
        try {
            Session current = session.expired() ? revalidate(server, session) : session;
            server.request(Server.Route.LOGOUT, current, "{}", null, 0);
            return true;
        } catch (Exception unavailable) {
            return false;
        }
    }
}
