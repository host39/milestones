package app.milestones;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.util.UUID;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.ScheduledThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import javax.net.ssl.HttpsURLConnection;

/** A transfer uses the selected server and a snapshot of its native session. */
final class Backup {
    private static final int MIB = 1024 * 1024;
    private static final int LIMIT = 1024 * MIB;
    private static final String ZIP = "application/zip";
    private static final String BINARY = "application/octet-stream";
    private static final String JSON = "application/json";
    private static final ScheduledThreadPoolExecutor timer = new ScheduledThreadPoolExecutor(3, action -> {
        Thread thread = new Thread(action, "backup-timeout");
        thread.setDaemon(true);
        return thread;
    });
    private static volatile long generation;
    private static volatile Backup active;
    private static Preview pending;

    static {
        timer.setRemoveOnCancelPolicy(true);
    }

    private final Session session;
    private final Server server;
    private final long started = generation;
    private volatile HttpsURLConnection connection;
    private volatile boolean cancelled;
    private Runnable abort;

    Backup(Server server, Session session) {
        this.server = server;
        this.session = session;
    }

    static synchronized void reset() {
        generation++;
        if (active != null) active.cancel();
        if (pending != null) pending.close();
    }

    private void cancel() {
        synchronized (Backup.class) {
            if (active != this || cancelled) return;
            cancelled = true;
            // Keep abort and disconnect independent of each other and the session queue.
            timer.execute(abort);
            HttpsURLConnection http = connection;
            if (http != null) timer.execute(http::disconnect);
        }
    }

    boolean cancelled() {
        return cancelled;
    }

    void check() throws Server.Failure {
        if (started != generation) throw new Server.Failure("STALE");
        // A backup is readable, so it never goes to or comes from the server of an encrypted account.
        if (session.device != null) throw new Server.Failure("INVALID");
        session.check(server.origin, session.owner);
        if (cancelled) throw new Server.Failure("UNAVAILABLE");
    }

    interface Action<T> {
        T run() throws Exception;
    }

    // Called only on the single file worker. The timer also interrupts slow HTTP writes.
    <T> T transfer(Action<T> action, Runnable abort) throws Exception {
        this.abort = abort;
        synchronized (Backup.class) {
            active = this;
        }
        long remaining = Math.min(330000, session.expires - System.currentTimeMillis());
        ScheduledFuture<?> timeout = timer.schedule(this::cancel, remaining, TimeUnit.MILLISECONDS);
        try {
            check();
            T result = action.run();
            check();
            return result;
        } finally {
            timeout.cancel(false);
            synchronized (Backup.class) {
                active = null;
            }
        }
    }

    private HttpsURLConnection connect(String path, String accept) throws IOException {
        check();
        HttpsURLConnection http = (HttpsURLConnection) URI.create(
                server.origin + "/api/v1/backups" + path).toURL().openConnection();
        server.configure(http, session, false);
        http.setRequestProperty("X-Milestones-Owner", session.owner);
        http.setRequestProperty("Accept", accept);
        if (active == this) http.setReadTimeout(330000);
        connection = http;
        check();
        return http;
    }

    private static OutputStream post(HttpsURLConnection http, String type, int length) throws IOException {
        http.setDoOutput(true);
        http.setRequestMethod("POST");
        http.setRequestProperty("Content-Type", type);
        http.setFixedLengthStreamingMode(length);
        return http.getOutputStream();
    }

    private static void json(HttpsURLConnection http, String body) throws IOException {
        byte[] bytes = body.getBytes(StandardCharsets.UTF_8);
        try (OutputStream output = post(http, JSON, bytes.length)) {
            output.write(bytes);
        }
    }

    private InputStream response(HttpsURLConnection http, int expected, String type) throws IOException {
        int status = http.getResponseCode();
        if (status == 401 || status == 403) throw new Server.Failure("DENIED");
        if (status == 409) throw new Server.Failure("CONFLICT");
        if (status == 404) throw new Server.Failure("MISSING");
        if (status == 429) throw new Server.Failure("RATE");
        if (status == 400 || status == 413 || status == 415 || status == 422)
            throw new Server.Failure("INVALID_BACKUP");
        if (status != expected || !type.equals(http.getContentType())) throw new Server.Failure("RESPONSE");
        check();
        return http.getInputStream();
    }

    private String metadata(HttpsURLConnection http, int status) throws IOException {
        try (InputStream input = response(http, status, JSON)) {
            String body = Server.read(input, 64 * 1024);
            check();
            return body;
        }
    }

    String job(String id, String selection) throws IOException {
        if ((id == null) == (selection == null)) throw new Server.Failure("INVALID");
        HttpsURLConnection http = connect(id == null ? "" : "/" + Server.record(id), JSON);
        try {
            if (selection != null) json(http, selection);
            return metadata(http, id == null ? 202 : 200);
        } finally {
            http.disconnect();
        }
    }

    String current() throws IOException {
        HttpsURLConnection http = connect("/current", JSON);
        try {
            return metadata(http, 200);
        } finally {
            http.disconnect();
        }
    }

    static int size(int value) throws Server.Failure {
        if (value <= 0 || value > LIMIT) throw new Server.Failure("INVALID");
        return value;
    }

    private void copy(InputStream input, OutputStream output, int min, int max) throws IOException {
        byte[] buffer = new byte[64 * 1024];
        int total = 0;
        int count;
        while ((count = input.read(buffer)) != -1) {
            check();
            if (count <= 0 || count > max - total) throw new Server.Failure("INVALID_BACKUP");
            output.write(buffer, 0, count);
            total += count;
        }
        if (total < min) throw new Server.Failure("INVALID_BACKUP");
    }

    interface Destination {
        void write(Download download) throws IOException;
    }

    interface Download {
        void copy(OutputStream output) throws IOException;
    }

    void save(String id, int bytes, String passwordBody, Destination destination) throws IOException {
        size(bytes);
        String type = passwordBody == null ? ZIP : BINARY;
        HttpsURLConnection http = connect("/" + Server.record(id) + "/download", type);
        try {
            if (passwordBody != null) json(http, passwordBody);
            try (InputStream input = response(http, 200, type)) {
                destination.write(output -> copy(input, output, bytes + (passwordBody == null ? 0 : 1),
                        bytes + (passwordBody == null ? 0 : MIB)));
            }
        } finally {
            http.disconnect();
        }
    }

    private static final class Preview {
        final String handle = UUID.randomUUID().toString();
        final Session session;
        final FileInputStream file;
        final boolean encrypted;
        ScheduledFuture<?> timeout;

        Preview(Session session, FileInputStream file, boolean encrypted) {
            this.session = session;
            this.file = file;
            this.encrypted = encrypted;
        }

        void close() {
            synchronized (Backup.class) {
                if (pending != this) return;
                pending = null;
                timeout.cancel(false);
                try {
                    file.close();
                } catch (IOException ignored) {
                    // Already unlinked. There is no pathname or grant to clean up.
                }
            }
        }
    }

    private static synchronized Preview take(Session session, String handle) throws Server.Failure {
        if (pending == null || !pending.handle.equals(handle)
                || !pending.session.origin.equals(session.origin) || !pending.session.owner.equals(session.owner)
                || !pending.session.token.equals(session.token)) throw new Server.Failure("EXPIRED");
        Preview preview = pending;
        pending = null;
        preview.timeout.cancel(false);
        return preview;
    }

    void discard(String handle) throws IOException {
        check();
        take(session, handle).file.close();
    }

    private Preview stage(File directory, InputStream input, boolean encrypted) throws IOException {
        File path = File.createTempFile("backup", null, directory);
        FileInputStream file = new FileInputStream(path);
        try (FileOutputStream output = new FileOutputStream(path)) {
            // Unlink before writing a byte. Neither another provider nor process death
            // can replace or leave behind the archive the user previews.
            if (!path.delete()) throw new IOException();
            copy(input, output, 1, LIMIT + (encrypted ? MIB : 0));
            return new Preview(session, file, encrypted);
        } catch (IOException | RuntimeException error) {
            file.close();
            throw error;
        }
    }

    interface Result<T> {
        T parse(String handle, String body) throws Exception;
    }

    <T> T preview(File directory, InputStream input, String password, Result<T> result) throws Exception {
        synchronized (Backup.class) {
            check();
            if (pending != null) pending.close();
        }
        Preview preview = stage(directory, input, password != null);
        try {
            T value = result.parse(preview.handle, upload(preview, password, "preview", null));
            synchronized (Backup.class) {
                check();
                long remaining = Math.min(600000, session.expires - System.currentTimeMillis());
                preview.timeout = timer.schedule(preview::close, remaining, TimeUnit.MILLISECONDS);
                pending = preview;
            }
            return value;
        } catch (Exception error) {
            preview.file.close();
            throw error;
        }
    }

    String restore(String handle, String password, String token) throws IOException {
        check();
        Preview preview = take(session, handle);
        try (FileInputStream file = preview.file) {
            if (preview.encrypted != (password != null)) throw new Server.Failure("INVALID_BACKUP");
            file.getChannel().position(0);
            return upload(preview, password, token == null ? "merge" : "replace", token);
        }
    }

    private String upload(Preview preview, String password, String operation, String token) throws IOException {
        String type = ZIP;
        byte[] prefix = new byte[0];
        byte[] suffix = new byte[0];
        if (password != null) {
            String boundary = UUID.randomUUID().toString();
            type = "multipart/form-data; boundary=" + boundary;
            prefix = ("--" + boundary + "\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\n"
                    + password + "\r\n--" + boundary + "\r\nContent-Disposition: form-data; name=\"file\";"
                    + " filename=\"backup.zip.age\"\r\nContent-Type: " + BINARY + "\r\n\r\n")
                    .getBytes(StandardCharsets.UTF_8);
            suffix = ("\r\n--" + boundary + "--\r\n").getBytes(StandardCharsets.UTF_8);
        }
        int length = (int) preview.file.getChannel().size();
        HttpsURLConnection http = connect("/" + operation + (password == null ? "" : "/encrypted"), JSON);
        try {
            if (token != null) http.setRequestProperty("If-Match", "\"REPLACE-" + token + "\"");
            try (OutputStream output = post(http, type, prefix.length + length + suffix.length)) {
                output.write(prefix);
                copy(preview.file, output, length, length);
                output.write(suffix);
            }
            return metadata(http, 200);
        } finally {
            http.disconnect();
        }
    }
}
