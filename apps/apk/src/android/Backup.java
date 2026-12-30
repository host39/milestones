package app.milestones;

import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.UUID;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.ScheduledThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/** A transfer uses the selected server and a snapshot of its native session. */
final class Backup {
    private static final int LIMIT = 513 * 1024 * 1024;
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
    private final Scratch scratch;
    private final long started = generation;
    private volatile boolean cancelled;
    private Runnable abort;

    Backup(Server server, Session session, Scratch scratch) {
        this.server = server;
        this.session = session;
        this.scratch = scratch;
    }

    interface Archive extends java.io.Closeable {
        InputStream read() throws IOException;
        OutputStream write() throws IOException;
        long size();
    }

    interface Scratch {
        Archive open(File directory) throws IOException;
    }

    interface Device extends Server.Device {
        String backup(Session expected, String name, Archive file, String selection, String password,
                String replacement, String transfer) throws Exception;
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
            timer.execute(abort);
        }
    }

    boolean cancelled() {
        return cancelled;
    }

    void check() throws Server.Failure {
        if (started != generation) throw new Server.Failure("STALE");
        if (!(session.device instanceof Device)) throw new Server.Failure("LOCKED");
        session.check(server.origin, session.owner);
        if (cancelled) throw new Server.Failure("UNAVAILABLE");
    }

    interface Action<T> {
        T run() throws Exception;
    }

    // Called only on the single file worker, independently of the session queue.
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

    private Device engine() throws Server.Failure {
        check();
        return (Device) session.device;
    }

    String save(File directory, String selection, String password, Destination destination)
            throws Exception {
        try (Archive file = scratch.open(directory)) {
            String result = engine().backup(session, "writeBackup", file, selection, password, null, null);
            long length = file.size();
            if (length <= 0 || length > LIMIT) throw new Server.Failure("INVALID_BACKUP");
            check();
            try (InputStream input = file.read()) {
                destination.write(output -> copy(input, output, (int) length, (int) length));
            }
            return result;
        }
    }

    private static final class Preview {
        final String handle = UUID.randomUUID().toString();
        final Session session;
        final Archive file;
        final boolean encrypted;
        ScheduledFuture<?> timeout;

        Preview(Session session, Archive file, boolean encrypted) {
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
        Archive file = scratch.open(directory);
        try (OutputStream output = file.write()) {
            copy(input, output, 1, LIMIT);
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
            String summary = engine().backup(session, "previewBackup", preview.file,
                    null, password, null, null);
            T value = result.parse(preview.handle, summary);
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

    String restore(String handle, String password, String replacement, String transfer)
            throws Exception {
        check();
        Preview preview = take(session, handle);
        try (Archive file = preview.file) {
            if (preview.encrypted != (password != null)) throw new Server.Failure("INVALID_BACKUP");
            return engine().backup(session, "restoreBackup", file, null, password, replacement, transfer);
        }
    }
}
