package app.milestones;

import android.util.AtomicFile;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;

/** One origin and its session, neither of them in a device backup. */
final class SessionStore {
    private final AtomicFile origin;
    private final Sealed sealed;

    SessionStore(File directory) {
        origin = new AtomicFile(new File(directory, "server"));
        sealed = new Sealed(new File(directory, "session"), "milestones.reader");
    }

    Server server() throws IOException {
        if (!origin.getBaseFile().exists()) return null;
        return new Server(new String(origin.readFully(), StandardCharsets.UTF_8));
    }

    void select(Server server) throws Exception {
        clear();
        Sealed.write(origin, server.origin.getBytes(StandardCharsets.UTF_8));
    }

    void clear() throws Exception {
        Backup.reset();
        sealed.clear();
    }

    void save(Session session) throws Exception {
        Backup.reset();
        ByteArrayOutputStream buffer = new ByteArrayOutputStream();
        try (DataOutputStream data = new DataOutputStream(buffer)) {
            data.writeUTF(session.owner);
            data.writeLong(session.expires);
            data.writeUTF(session.token);
            data.writeUTF(session.login);
        }
        sealed.write(session.origin, buffer.toByteArray());
    }

    Session read(Server server) throws Exception {
        if (!sealed.exists()) return null;
        try (DataInputStream data = new DataInputStream(new ByteArrayInputStream(sealed.read(server.origin)))) {
            Session session = new Session(server.origin, data.readUTF(), data.readLong(), data.readUTF(), data.readUTF());
            session.check(server.origin, session.owner);
            return session;
        } catch (Exception unavailable) {
            clear();
            return null;
        }
    }
}
