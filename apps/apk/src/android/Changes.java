package app.milestones;

import java.io.IOException;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.ScheduledThreadPoolExecutor;
import java.util.concurrent.SynchronousQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;
import javax.net.ssl.HttpsURLConnection;

/** One socket across activity instances. Never block the session queue or UI on a streaming read. */
final class Changes {
    private static final ThreadPoolExecutor reader = new ThreadPoolExecutor(
            1, 1, 0L, TimeUnit.MILLISECONDS, new SynchronousQueue<>());
    private static final ScheduledThreadPoolExecutor timer = new ScheduledThreadPoolExecutor(1);
    private static volatile Changes current;
    private final HttpsURLConnection http;
    private final String generation;

    static {
        timer.setRemoveOnCancelPolicy(true);
    }

    private Changes(Server server, String generation) throws IOException {
        this.generation = generation;
        http = (HttpsURLConnection) server.url(Server.Route.CHANGES, null, 0).openConnection();
    }

    static synchronized void stop(String generation) {
        Changes previous = current;
        if (previous == null || (generation != null && !previous.generation.equals(generation))) return;
        current = null;
        timer.execute(previous.http::disconnect);
    }

    static synchronized void start(Server server, Session session, String generation,
                                   Consumer<String> cursor, Consumer<String> end) throws IOException {
        Changes stream = new Changes(server, generation);
        stop(null);
        current = stream;
        try {
            reader.execute(() -> stream.read(server, session, cursor, end));
        } catch (RuntimeException busy) {
            current = null;
            throw busy;
        }
    }

    private void read(Server server, Session session, Consumer<String> cursor, Consumer<String> end) {
        if (current != this) return;
        long remaining = Math.min(70000, session.expires - System.currentTimeMillis());
        ScheduledFuture<?> deadline = timer.schedule(http::disconnect, remaining, TimeUnit.MILLISECONDS);
        String code = "RETRY";
        try {
            server.changes(http, session, value -> {
                if (current == this) cursor.accept(value);
            });
        } catch (Server.Failure failure) {
            if ("DENIED".equals(failure.code)) code = "DENIED";
        } catch (Exception unavailable) {
            // Report only a retry signal. No response body or transport error reaches IPC.
        } finally {
            deadline.cancel(false);
            http.disconnect();
        }
        synchronized (Changes.class) {
            if (current != this) return;
            current = null;
        }
        end.accept(code);
    }
}
